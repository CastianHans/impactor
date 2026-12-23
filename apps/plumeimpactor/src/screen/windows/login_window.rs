use iced::futures::SinkExt;
use iced::widget::{button, column, container, row, text, text_input};
use iced::{Alignment, Element, Fill, Task, window};
use plume_core::auth::{TwoFactorAction, TwoFactorMethod, TwoFactorRequest};
use plume_core::{AnisetteConfiguration, auth::Account};
use plume_store::{AccountStore, GsaAccount};
use rust_i18n::t;
use std::sync::mpsc as std_mpsc;

use crate::appearance;

#[derive(Debug, Clone)]
pub enum Message {
    EmailChanged(String),
    PasswordChanged(String),
    LoginSubmit,
    LoginCancel,
    LoginSuccess(GsaAccount),
    LoginFailed(String),
    TwoFactorCodeChanged(String),
    TwoFactorSubmit,
    TwoFactorCancel,
    SendCodeViaSms(u32),
    LoadPhones,
    Progress(&'static str),
    RequestTwoFactor {
        sms: bool,
        phones: Vec<(u32, String)>,
    },
}

#[derive(Default)]
pub struct LoginWindow {
    progress: Option<&'static str>,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    loading_phones: bool,
    pub window_id: Option<window::Id>,
    email: String,
    password: String,
    two_factor_code: String,
    login_error: Option<String>,
    two_factor_error: Option<String>,
    is_logging_in: bool,
    show_two_factor: bool,
    two_factor_is_sms: bool,
    trusted_phones: Vec<(u32, String)>,
    two_factor_tx: Option<std_mpsc::Sender<Result<TwoFactorAction, String>>>,
}

impl LoginWindow {
    pub fn new() -> (Self, Task<Message>) {
        let (id, task) = window::open(window::Settings {
            size: iced::Size::new(420.0, 395.0),
            exit_on_close_request: false,
            position: window::Position::Centered,
            resizable: false,
            decorations: true,
            ..Default::default()
        });

        (
            Self {
                window_id: Some(id),
                ..Default::default()
            },
            task.discard(),
        )
    }

    pub fn window_id(&self) -> Option<window::Id> {
        self.window_id
    }

    pub fn saved(&self) -> bool {
        self.login_error.is_none()
    }

    fn respond(&mut self, action: TwoFactorAction) -> Task<Message> {
        if self.is_logging_in || !self.show_two_factor {
            return Task::none();
        }
        self.loading_phones = matches!(action, TwoFactorAction::LoadPhones);
        self.progress = Some(match &action {
            TwoFactorAction::LoadPhones => "Checking SMS options...",
            TwoFactorAction::SubmitCode(_) => "Verifying with Apple...",
            TwoFactorAction::SendSms(_) => "Requesting SMS...",
        });
        if !self
            .two_factor_tx
            .as_ref()
            .is_some_and(|tx| tx.send(Ok(action)).is_ok())
        {
            return self.update(Message::LoginFailed(
                "Session ended. Please sign in again.".into(),
            ));
        }
        self.two_factor_code.clear();
        self.two_factor_error = None;
        self.is_logging_in = true;
        Task::none()
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::EmailChanged(email) => {
                self.email = email;
                Task::none()
            }
            Message::PasswordChanged(password) => {
                self.password = password;
                Task::none()
            }
            Message::Progress(stage) => {
                self.progress = Some(stage);
                Task::none()
            }
            Message::LoginSubmit => {
                if self.is_logging_in || self.show_two_factor {
                    return Task::none();
                }
                if self.email.trim().is_empty() || self.password.is_empty() {
                    self.login_error = Some("Email and password required".to_string());
                    return Task::none();
                }

                self.is_logging_in = true;
                self.show_two_factor = false;
                self.login_error = None;
                self.two_factor_error = None;
                let email = self.email.trim().to_string();
                let password = self.password.clone();
                self.password.clear();

                let (tx, rx) = std_mpsc::channel::<Result<TwoFactorAction, String>>();
                self.two_factor_tx = Some(tx);

                self.progress = Some("Getting Anisette data...");
                let (cancel, cancelled) = tokio::sync::oneshot::channel();
                self.cancel = Some(cancel);
                Task::run(Self::perform_login(email, password, rx, cancelled), |msg| {
                    msg
                })
            }
            Message::RequestTwoFactor { sms, phones } => {
                self.show_two_factor = true;
                self.is_logging_in = false;
                self.progress = None;
                self.two_factor_is_sms = sms;
                self.trusted_phones = phones;
                self.two_factor_code.clear();
                self.login_error = None;
                self.two_factor_error = (self.loading_phones && self.trusted_phones.is_empty())
                    .then(|| "No SMS options available. Enter your device code.".into());
                self.loading_phones = false;
                Task::none()
            }
            Message::LoginCancel | Message::TwoFactorCancel => {
                self.cancel = None;
                self.two_factor_tx = None;
                self.two_factor_code.clear();
                self.password.clear();
                Task::none()
            }
            Message::LoginSuccess(account) => {
                let path = crate::defaults::get_data_path().join("accounts.json");
                if AccountStore::load_sync(&Some(path))
                    .and_then(|mut store| store.accounts_add_sync(account))
                    .is_err()
                {
                    return self.update(Message::LoginFailed(
                        "Signed in, but could not save the account.".into(),
                    ));
                }
                self.login_error = None;
                Task::none()
            }
            Message::LoginFailed(error) => {
                self.is_logging_in = false;
                self.show_two_factor = false;
                self.progress = None;
                self.loading_phones = false;
                self.two_factor_code.clear();
                self.trusted_phones.clear();
                self.two_factor_error = None;
                self.login_error = Some(error);
                self.two_factor_tx = None;
                self.cancel = None;
                Task::none()
            }
            Message::TwoFactorCodeChanged(code) => {
                self.two_factor_code = code;
                self.two_factor_error = None;
                Task::none()
            }
            Message::TwoFactorSubmit => {
                if self.is_logging_in {
                    return Task::none();
                }
                let code = self.two_factor_code.trim().to_string();
                if code.len() != 6 || !code.bytes().all(|c| c.is_ascii_digit()) {
                    self.two_factor_error = Some("Enter the six-digit code.".into());
                    return Task::none();
                }
                self.respond(TwoFactorAction::SubmitCode(code))
            }
            Message::SendCodeViaSms(id) => self.respond(TwoFactorAction::SendSms(id)),
            Message::LoadPhones => self.respond(TwoFactorAction::LoadPhones),
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        if self.show_two_factor {
            iced::widget::scrollable(self.view_two_factor()).into()
        } else {
            iced::widget::scrollable(self.view_login()).into()
        }
    }

    fn view_login(&self) -> Element<'_, Message> {
        let email_input = text_input("claration@riseup.net", &self.email)
            .on_input(Message::EmailChanged)
            .padding(8)
            .width(Fill);

        let mut password_input = text_input("password", &self.password)
            .on_input(Message::PasswordChanged)
            .secure(true)
            .padding(8)
            .width(Fill);
        if !self.is_logging_in {
            password_input = password_input.on_submit(Message::LoginSubmit);
        }

        let mut content = column![
            text(t!("login_only_set_to_fruit")).size(14),
            text(t!("login_email")).size(14),
            email_input,
            text(t!("login_password")).size(14),
            password_input,
        ]
        .spacing(appearance::THEME_PADDING)
        .align_x(Alignment::Start);

        if let Some(stage) = self.progress {
            content = content.push(text(stage).size(14));
        }
        if let Some(error) = &self.login_error {
            content = content.push(text(error).style(|_theme| text::Style {
                color: Some(iced::Color::from_rgb(1.0, 0.3, 0.3)),
            }));
        }

        let buttons = row![
            container(text("")).width(Fill),
            button(text(t!("cancel")))
                .on_press(Message::LoginCancel)
                .style(appearance::s_button),
            button(text(if self.is_logging_in {
                t!("login_loading")
            } else {
                t!("next")
            }))
            .on_press_maybe(if self.is_logging_in {
                None
            } else {
                Some(Message::LoginSubmit)
            })
            .style(appearance::p_button),
        ]
        .spacing(appearance::THEME_PADDING);

        content = content.push(container(text("")).width(Fill));
        content = content.push(buttons);

        container(content).padding(appearance::THEME_PADDING).into()
    }

    fn view_two_factor(&self) -> Element<'_, Message> {
        let mut code_input = text_input("Verification Code", &self.two_factor_code)
            .on_input(Message::TwoFactorCodeChanged)
            .padding(8)
            .width(Fill);
        if !self.is_logging_in {
            code_input = code_input.on_submit(Message::TwoFactorSubmit);
        }

        let description = if self.two_factor_is_sms {
            t!("login_two_fa_sms_desc")
        } else {
            t!("login_two_fa_desc")
        };

        let mut content = column![
            text(t!("login_two_fa")).size(20),
            text(description).size(14),
            code_input,
        ]
        .spacing(appearance::THEME_PADDING)
        .padding(appearance::THEME_PADDING)
        .align_x(Alignment::Start);

        if let Some(stage) = self.progress {
            content = content.push(text(stage).size(14));
        }
        if let Some(error) = &self.two_factor_error {
            content = content.push(text(error).style(|_theme| text::Style {
                color: Some(iced::Color::from_rgb(1.0, 0.3, 0.3)),
            }));
        }

        if !self.two_factor_is_sms && self.trusted_phones.is_empty() {
            content = content.push(
                button(text("Show SMS options").size(13))
                    .on_press_maybe((!self.is_logging_in).then_some(Message::LoadPhones))
                    .style(appearance::s_button)
                    .padding(6),
            );
        }
        if !self.trusted_phones.is_empty() {
            content = content.push(text(t!("login_no_code")).size(13));
            for (id, last_two) in &self.trusted_phones {
                let label = if last_two.is_empty() {
                    t!("login_send_sms").to_string()
                } else {
                    format!("{} \u{2022}\u{2022}{}", t!("login_send_sms"), last_two)
                };
                let sms_button = button(text(label).size(13))
                    .on_press_maybe(if self.is_logging_in {
                        None
                    } else {
                        Some(Message::SendCodeViaSms(*id))
                    })
                    .style(appearance::s_button)
                    .padding(6);
                content = content.push(sms_button);
            }
        }

        let buttons = row![
            button(text(t!("cancel")))
                .on_press(Message::TwoFactorCancel)
                .style(appearance::s_button)
                .padding(8),
            button(text(if self.is_logging_in {
                t!("login_verifying")
            } else {
                t!("login_verify")
            }))
            .on_press_maybe(if self.is_logging_in {
                None
            } else {
                Some(Message::TwoFactorSubmit)
            })
            .style(appearance::p_button)
            .padding(8),
        ]
        .spacing(appearance::THEME_PADDING);

        content = content.push(buttons);
        container(content).padding(20).into()
    }

    fn perform_login(
        email: String,
        password: String,
        two_factor_rx: std_mpsc::Receiver<Result<TwoFactorAction, String>>,
        cancelled: tokio::sync::oneshot::Receiver<()>,
    ) -> impl iced::futures::Stream<Item = Message> {
        iced::stream::channel(
            10,
            move |mut output: futures::channel::mpsc::Sender<Message>| async move {
                let (bridge_tx, mut bridge_rx) = tokio::sync::mpsc::unbounded_channel::<Message>();
                let email_clone = email.clone();

                std::thread::spawn(move || {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .unwrap();

                    let anisette_config = AnisetteConfiguration::default()
                        .set_configuration_path(crate::defaults::get_data_path());

                    let work = async {
                        let anisette =
                            plume_core::auth::anisette_data::AnisetteData::new(anisette_config)
                                .await?;
                        let _ = bridge_tx.send(Message::Progress("Signing in with Apple..."));
                        let account = Account::login_interactive(
                            || Ok((email_clone.clone(), password.clone())),
                            |request: TwoFactorRequest| {
                                let phones = request
                                    .trusted_phone_numbers
                                    .iter()
                                    .map(|p| (p.id, p.last_two_digits.clone()))
                                    .collect();
                                let sms = request.method == TwoFactorMethod::Sms;
                                let _ = bridge_tx.send(Message::RequestTwoFactor { sms, phones });

                                match two_factor_rx.recv() {
                                    Ok(result) => result,
                                    Err(_) => {
                                        Err("Two-factor authentication cancelled".to_string())
                                    }
                                }
                            },
                            anisette,
                            true,
                        )
                        .await?;
                        let _ =
                            bridge_tx.send(Message::Progress("Loading Apple developer teams..."));
                        tokio::time::timeout(
                            std::time::Duration::from_secs(90),
                            plume_store::account_from_session(email_clone.clone(), account),
                        )
                        .await
                        .map_err(|_| {
                            plume_core::Error::AuthSrpWithMessage(
                                0,
                                "Apple team lookup timed out".into(),
                            )
                        })?
                    };
                    let final_msg = match rt
                        .block_on(futures::future::select(cancelled, Box::pin(work)))
                    {
                        futures::future::Either::Left(_) => return,
                        futures::future::Either::Right((Ok(gsa), _)) => Message::LoginSuccess(gsa),
                        futures::future::Either::Right((Err(e), _)) => {
                            Message::LoginFailed(e.to_string())
                        }
                    };
                    let _ = bridge_tx.send(final_msg);
                });

                let mut finished = false;
                while let Some(msg) = bridge_rx.recv().await {
                    finished = matches!(msg, Message::LoginSuccess(_) | Message::LoginFailed(_));
                    if output.send(msg).await.is_err() {
                        return;
                    }
                }
                if !finished {
                    let _ = output
                        .send(Message::LoginFailed(
                            "Sign-in ended. Please try again.".into(),
                        ))
                        .await;
                }
            },
        )
    }
}

#[cfg(test)]
mod local_login {
    use super::*;
    fn prompt() -> LoginWindow {
        let mut w = LoginWindow::default();
        let _ = w.update(Message::RequestTwoFactor {
            sms: false,
            phones: vec![],
        });
        w
    }
    #[test]
    fn disconnected_prompt_returns_to_login() {
        let mut w = prompt();
        w.two_factor_code = "123456".into();
        let _ = w.update(Message::TwoFactorSubmit);
        assert!(!w.show_two_factor && !w.is_logging_in && w.login_error.is_some());
    }
    #[test]
    fn close_releases_waiting_worker() {
        let mut w = prompt();
        let (tx, rx) = std_mpsc::channel();
        let (cancel, mut cancelled) = tokio::sync::oneshot::channel();
        w.cancel = Some(cancel);
        w.two_factor_tx = Some(tx);
        let _ = w.update(Message::LoginCancel);
        assert!(matches!(
            rx.try_recv(),
            Err(std_mpsc::TryRecvError::Disconnected)
        ));
        assert!(matches!(
            cancelled.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
    }
    #[test]
    fn submit_once_and_recover() {
        let mut w = prompt();
        let (tx, rx) = std_mpsc::channel();
        w.two_factor_tx = Some(tx);
        let _ = w.update(Message::TwoFactorCodeChanged("123456".into()));
        let _ = w.update(Message::TwoFactorSubmit);
        let _ = w.update(Message::TwoFactorSubmit);
        assert_eq!(rx.try_iter().count(), 1);
        assert!(w.two_factor_code.is_empty() && w.is_logging_in);
        let _ = w.update(Message::LoginFailed("timeout".into()));
        assert!(!w.show_two_factor && !w.is_logging_in && w.two_factor_tx.is_none());
    }
}
