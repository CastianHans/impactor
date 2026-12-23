// Implementing the SideStore Anisette v3 protocol

use std::{collections::HashMap, fs, io::Cursor, path::PathBuf};

use crate::adi_proxy::LOOKUP_CLIENT_INFO;
use anyhow::anyhow;
use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose;
use chrono::{DateTime, SubsecRound, Utc};
use futures_util::{SinkExt, stream::StreamExt};
use log::debug;
use plist::{Data, Dictionary};
use reqwest::{Client, ClientBuilder, RequestBuilder};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::time::Duration;
use tokio::time::{sleep, timeout};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use uuid::Uuid;

use crate::{AnisetteError, anisette_headers_provider::AnisetteHeadersProvider};

fn plist_to_string<T: serde::Serialize>(value: &T) -> Result<String, plist::Error> {
    plist_to_buf(value).map(|val| String::from_utf8(val).unwrap())
}

fn plist_to_buf<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, plist::Error> {
    let mut buf: Vec<u8> = Vec::new();
    let writer = Cursor::new(&mut buf);
    plist::to_writer_xml(writer, &value)?;
    Ok(buf)
}

fn bin_serialize<S>(x: &[u8], s: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    s.serialize_bytes(x)
}

fn bin_serialize_opt<S>(x: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    x.clone().map(|i| Data::new(i)).serialize(s)
}

fn bin_deserialize_opt<'de, D>(d: D) -> Result<Option<Vec<u8>>, D::Error>
where
    D: Deserializer<'de>,
{
    let s: Option<Data> = Deserialize::deserialize(d)?;
    Ok(s.map(|i| i.into()))
}

fn bin_deserialize_16<'de, D>(d: D) -> Result<[u8; 16], D::Error>
where
    D: Deserializer<'de>,
{
    let s: Data = Deserialize::deserialize(d)?;
    let s: Vec<u8> = s.into();
    s.try_into()
        .map_err(|_: Vec<u8>| serde::de::Error::custom("invalid Anisette identifier length"))
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        write!(&mut s, "{:02x}", b).unwrap();
    }
    s
}
fn base64_encode(data: &[u8]) -> String {
    general_purpose::STANDARD.encode(data)
}

#[derive(Clone, Deserialize)]
struct AnisetteClientInfo {
    client_info: String,
    user_agent: String,
}

#[derive(Serialize, Deserialize)]
pub struct AnisetteState {
    #[serde(
        serialize_with = "bin_serialize",
        deserialize_with = "bin_deserialize_16"
    )]
    keychain_identifier: [u8; 16],
    #[serde(
        serialize_with = "bin_serialize_opt",
        deserialize_with = "bin_deserialize_opt"
    )]
    adi_pb: Option<Vec<u8>>,
}

impl Default for AnisetteState {
    fn default() -> Self {
        AnisetteState {
            keychain_identifier: rand::random::<[u8; 16]>(),
            adi_pb: None,
        }
    }
}

impl AnisetteState {
    pub fn new() -> AnisetteState {
        AnisetteState::default()
    }

    pub fn is_provisioned(&self) -> bool {
        self.adi_pb.as_ref().is_some_and(|v| !v.is_empty())
    }

    fn md_lu(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(&self.keychain_identifier);
        hasher.finalize().into()
    }

    fn device_id(&self) -> String {
        Uuid::from_bytes(self.keychain_identifier).to_string()
    }
}
pub struct AnisetteClient {
    client_info: AnisetteClientInfo,
    url: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct ProvisionBodyData {
    header: Dictionary,
    request: Dictionary,
}

#[derive(Debug)]
pub struct AnisetteData {
    machine_id: String,
    one_time_password: String,
    routing_info: String,
    device_description: String,
    local_user_id: String,
    device_unique_identifier: String,
}

impl AnisetteData {
    pub fn get_headers(&self, serial: String) -> HashMap<String, String> {
        let dt: DateTime<Utc> = Utc::now().round_subsecs(0);

        HashMap::from_iter(
            [
                (
                    "X-Apple-I-Client-Time".to_string(),
                    dt.format("%+").to_string().replace("+00:00", "Z"),
                ),
                ("X-Apple-I-SRL-NO".to_string(), serial),
                ("X-Apple-I-TimeZone".to_string(), "UTC".to_string()),
                ("X-Apple-Locale".to_string(), "en_US".to_string()),
                ("X-Apple-I-MD-RINFO".to_string(), self.routing_info.clone()),
                ("X-Apple-I-MD-LU".to_string(), self.local_user_id.clone()),
                (
                    "X-Mme-Device-Id".to_string(),
                    self.device_unique_identifier.clone(),
                ),
                ("X-Apple-I-MD".to_string(), self.one_time_password.clone()),
                ("X-Apple-I-MD-M".to_string(), self.machine_id.clone()),
                (
                    "X-Mme-Client-Info".to_string(),
                    self.device_description.clone(),
                ),
            ]
            .into_iter(),
        )
    }
}

fn make_reqwest() -> Result<Client, AnisetteError> {
    let root = include_bytes!("../../../crates/plume_core/src/apple_root.der");
    static POOL: std::sync::OnceLock<Client> = std::sync::OnceLock::new();
    if let Some(c) = POOL.get() {
        return Ok(c.clone());
    }
    let client = ClientBuilder::new()
        .http1_title_case_headers()
        .tls_certs_merge([reqwest::Certificate::from_der(root)?])
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(16))
        .timeout(Duration::from_secs(25))
        .build()?;
    Ok(POOL.get_or_init(|| client).clone())
}

// Only for client_info and get_headers. Never retry an Apple sign-in or a code.
async fn service_json<T: serde::de::DeserializeOwned>(
    step: &str,
    request: impl Fn() -> RequestBuilder,
) -> Result<T, AnisetteError> {
    for attempt in 0..=1 {
        if attempt != 0 {
            sleep(Duration::from_millis(450)).await;
        }
        let result = match request().send().await {
            Ok(res) if !res.status().is_success() => {
                let status = res.status().as_u16();
                if attempt == 0
                    && transient(status)
                    && !res.headers().contains_key(reqwest::header::RETRY_AFTER)
                {
                    continue;
                }
                return Err(anyhow!("{step}: HTTP {status}").into());
            }
            Ok(res) => res.bytes().await,
            Err(e) => Err(e),
        };
        match result {
            Ok(bytes) => {
                return serde_json::from_slice(&bytes)
                    .map_err(|_| anyhow!("{step}: invalid service response").into());
            }
            Err(e)
                if attempt == 0
                    && !e.is_builder()
                    && (e.is_timeout() || e.is_connect() || e.is_request() || e.is_body()) =>
            {
                continue;
            }
            Err(e) => {
                let reason = if e.is_timeout() {
                    "timed out"
                } else {
                    "connection failed"
                };
                return Err(anyhow!("{step}: {reason}. Please try again later.").into());
            }
        }
    }
    unreachable!()
}

fn apple_field<'a>(
    doc: &'a plist::Value,
    section: &str,
    key: &str,
) -> Result<&'a str, AnisetteError> {
    doc.as_dictionary()
        .and_then(|d| d.get(section))
        .and_then(plist::Value::as_dictionary)
        .and_then(|d| d.get(key))
        .and_then(plist::Value::as_string)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Apple returned an incomplete reply ({section}/{key})").into())
}

fn transient(status: u16) -> bool {
    matches!(status, 502 | 503 | 504)
}

fn parse_apple(step: &str, status: u16, body: &[u8]) -> Result<plist::Value, AnisetteError> {
    if !(200..300).contains(&status) {
        return Err(anyhow!("Apple {step}: HTTP {status}").into());
    }
    match plist::Value::from_reader(Cursor::new(body)) {
        Ok(value) if value.as_dictionary().is_some() => Ok(value),
        _ => Err(anyhow!("Apple {step}: expected a property list (HTTP {status})").into()),
    }
}

// Retry only lookup and the initial machine request. Never resubmit a completed
// transaction, sign-in or verification code. Do not log reply bodies or keys.
async fn apple_step(
    step: &str,
    replay_safe: bool,
    request: impl Fn() -> RequestBuilder,
) -> Result<plist::Value, AnisetteError> {
    for attempt in 0..3 {
        let result = request().send().await;
        let retry = match &result {
            Ok(r) => transient(r.status().as_u16()) && !r.headers().contains_key("retry-after"),
            Err(e) => e.is_connect() || e.is_timeout(),
        };
        if retry && replay_safe && attempt < 2 {
            drop(result);
            sleep(Duration::from_secs(2 << attempt)).await;
            continue;
        }
        let r = result?;
        let status = r.status().as_u16();
        if !r.status().is_success() {
            return parse_apple(step, status, &[]);
        }
        let payload = r.bytes().await?;
        let parsed = parse_apple(step, status, &payload);
        if parsed.is_err() && replay_safe && attempt < 2 {
            sleep(Duration::from_secs(2 << attempt)).await;
            continue;
        }
        return parsed;
    }
    Err(anyhow!("Apple {step}: could not finish registration").into())
}

fn normalize_client(info: &str) -> String {
    // Keep the server's model, version and build; normalize only the OS label.
    info.replace("<macOS;", "<Mac OS X;")
}

fn save_state(path: &std::path::Path, state: &AnisetteState) -> Result<(), AnisetteError> {
    use std::io::Write as _;
    let tmp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let result = (|| -> Result<(), AnisetteError> {
        file.write_all(&plist_to_buf(state)?)?;
        file.sync_all()?;
        drop(file);
        let checked: AnisetteState = plist::from_file(&tmp)?;
        if checked.keychain_identifier != state.keychain_identifier
            || checked.adi_pb != state.adi_pb
        {
            return Err(anyhow!("Anisette cache verification failed").into());
        }
        if path.exists() {
            let backup = path.with_extension(format!("plist.{}.bak", Uuid::new_v4()));
            fs::copy(path, backup)?;
        }
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

impl AnisetteClient {
    pub async fn new(url: String) -> Result<AnisetteClient, AnisetteError> {
        // Share only the public client description. OTPs are always freshly requested.
        static INFO: tokio::sync::OnceCell<AnisetteClientInfo> = tokio::sync::OnceCell::const_new();
        let client_info = if url == SIDESTORE {
            INFO.get_or_try_init(|| Self::load_info(SIDESTORE))
                .await?
                .clone()
        } else {
            Self::load_info(&url).await?
        };
        Ok(AnisetteClient { client_info, url })
    }

    async fn load_info(url: &str) -> Result<AnisetteClientInfo, AnisetteError> {
        let path = format!("{url}/v3/client_info");
        let http_client = make_reqwest()?;
        let mut client_info: AnisetteClientInfo = service_json(
            if url == SIDESTORE {
                "SideStore client_info"
            } else {
                "Anisette client_info"
            },
            || http_client.get(&path),
        )
        .await?;
        client_info.client_info = normalize_client(&client_info.client_info);
        if client_info.client_info.split('<').count() < 4 {
            return Err(anyhow!("Invalid Anisette client information").into());
        }
        Ok(client_info)
    }

    fn build_apple_request(
        &self,
        state: &AnisetteState,
        builder: RequestBuilder,
        client_info: &str,
    ) -> RequestBuilder {
        let dt: DateTime<Utc> = Utc::now().round_subsecs(0);

        builder
            .header("X-Mme-Client-Info", client_info)
            .header("User-Agent", &self.client_info.user_agent)
            .header("Content-Type", "text/x-xml-plist")
            .header("X-Apple-I-MD-LU", encode_hex(&state.md_lu()))
            .header("X-Mme-Device-Id", state.device_id())
            .header("X-Apple-I-Client-Time", dt.format("%+").to_string())
            .header("X-Apple-I-TimeZone", "UTC")
            .header("X-Apple-Locale", "en_US")
    }

    pub async fn get_headers(&self, state: &AnisetteState) -> Result<AnisetteData, AnisetteError> {
        let path = format!("{}/v3/get_headers", self.url);
        let http_client = make_reqwest()?;

        #[derive(Serialize)]
        struct GetHeadersBody {
            identifier: String,
            adi_pb: String,
        }
        let body = GetHeadersBody {
            identifier: base64_encode(&state.keychain_identifier),
            adi_pb: base64_encode(
                state
                    .adi_pb
                    .as_ref()
                    .ok_or(AnisetteError::AnisetteNotProvisioned)?,
            ),
        };

        #[derive(Deserialize)]
        #[serde(tag = "result")]
        enum AnisetteHeaders {
            GetHeadersError {
                message: String,
            },
            Headers {
                #[serde(rename = "X-Apple-I-MD-M")]
                machine_id: String,
                #[serde(rename = "X-Apple-I-MD")]
                one_time_password: String,
                #[serde(rename = "X-Apple-I-MD-RINFO")]
                routing_info: String,
            },
        }

        let headers: AnisetteHeaders = service_json(
            if self.url == SIDESTORE {
                "SideStore get_headers"
            } else {
                "Anisette get_headers"
            },
            || http_client.post(&path).json(&body),
        )
        .await?;
        match headers {
            AnisetteHeaders::GetHeadersError { message } => {
                if message.contains("-45061") {
                    Err(AnisetteError::AnisetteNotProvisioned)
                } else {
                    Err(anyhow!("Anisette service could not provide headers").into())
                }
            }
            AnisetteHeaders::Headers {
                machine_id,
                one_time_password,
                routing_info,
            } if [&machine_id, &one_time_password, &routing_info]
                .iter()
                .all(|v| !v.is_empty() && reqwest::header::HeaderValue::from_str(v).is_ok()) =>
            {
                Ok(AnisetteData {
                    machine_id,
                    one_time_password,
                    routing_info,
                    device_description: self.client_info.client_info.clone(),
                    local_user_id: encode_hex(&state.md_lu()),
                    device_unique_identifier: state.device_id(),
                })
            }
            _ => Err(anyhow!("Invalid Anisette headers").into()),
        }
    }

    pub async fn provision(&self, state: &mut AnisetteState) -> Result<(), AnisetteError> {
        timeout(Duration::from_secs(80), self.provision_steps(state))
            .await
            .map_err(|_| anyhow!("Anisette registration timed out"))?
    }

    async fn provision_steps(&self, state: &mut AnisetteState) -> Result<(), AnisetteError> {
        let http_client = make_reqwest()?;
        let bag = apple_step("lookup", true, || {
            self.build_apple_request(
                state,
                http_client.get("https://gsa.apple.com/grandslam/GsService2/lookup"),
                LOOKUP_CLIENT_INFO,
            )
        })
        .await?;
        let start_provisioning_url = apple_field(&bag, "urls", "midStartProvisioning")?;
        let end_provisioning_url = apple_field(&bag, "urls", "midFinishProvisioning")?;
        for u in [start_provisioning_url, end_provisioning_url] {
            if !u.starts_with("https://gsa.apple.com/grandslam/MidService/") {
                return Err(anyhow!("Unexpected Apple provisioning service").into());
            }
        }

        let provision_ws_url =
            format!("{}/v3/provisioning_session", self.url).replace("https://", "wss://");
        let (mut connection, _) =
            timeout(Duration::from_secs(25), connect_async(&provision_ws_url))
                .await
                .map_err(|_| anyhow!("Anisette connection timed out"))??;

        #[derive(Deserialize)]
        #[serde(tag = "result")]
        enum ProvisionInput {
            GiveIdentifier,
            GiveStartProvisioningData,
            GiveEndProvisioningData {
                #[allow(dead_code)] // it's not even dead, rust just has problems
                cpim: String,
            },
            ProvisioningSuccess {
                #[allow(dead_code)] // it's not even dead, rust just has problems
                adi_pb: String,
            },
        }

        let mut phase = 0;
        loop {
            let data = timeout(Duration::from_secs(22), connection.next())
                .await
                .map_err(|_| anyhow!("Anisette service timed out"))?
                .ok_or_else(|| anyhow!("Anisette service closed the session"))??;
            if data.is_text() {
                let txt = data.to_text()?;
                let msg: ProvisionInput = serde_json::from_str(txt)?;
                let expected = match &msg {
                    ProvisionInput::GiveIdentifier => 0,
                    ProvisionInput::GiveStartProvisioningData => 1,
                    ProvisionInput::GiveEndProvisioningData { .. } => 2,
                    ProvisionInput::ProvisioningSuccess { .. } => 3,
                };
                if phase != expected {
                    return Err(anyhow!("Unexpected Anisette registration sequence").into());
                }
                phase += 1;
                match msg {
                    ProvisionInput::GiveIdentifier => {
                        #[derive(Serialize)]
                        struct Identifier {
                            identifier: String, // base64
                        }
                        let identifier = Identifier {
                            identifier: base64_encode(&state.keychain_identifier),
                        };
                        connection
                            .send(Message::Text(serde_json::to_string(&identifier)?.into()))
                            .await?;
                    }
                    ProvisionInput::GiveStartProvisioningData => {
                        let http_client = make_reqwest()?;
                        let body_data = ProvisionBodyData {
                            header: Dictionary::new(),
                            request: Dictionary::new(),
                        };
                        let xml = plist_to_string(&body_data)?;
                        let protocol_val = apple_step("startMachineProvisioning", true, || {
                            self.build_apple_request(
                                state,
                                http_client.post(start_provisioning_url),
                                &self.client_info.client_info,
                            )
                            .body(xml.clone())
                        })
                        .await?;
                        let spim = apple_field(&protocol_val, "Response", "spim")?;
                        debug!("GiveStartProvisioningData");
                        #[derive(Serialize)]
                        struct Spim {
                            spim: String, // base64
                        }
                        let spim = Spim {
                            spim: spim.to_string(),
                        };
                        connection
                            .send(Message::Text(serde_json::to_string(&spim)?.into()))
                            .await?;
                    }
                    ProvisionInput::GiveEndProvisioningData { cpim } => {
                        let http_client = make_reqwest()?;
                        let body_data = ProvisionBodyData {
                            header: Dictionary::new(),
                            request: Dictionary::from_iter([("cpim", cpim)].into_iter()),
                        };
                        let xml = plist_to_string(&body_data)?;
                        let protocol_val = apple_step("finishMachineProvisioning", false, || {
                            self.build_apple_request(
                                state,
                                http_client.post(end_provisioning_url),
                                &self.client_info.client_info,
                            )
                            .body(xml.clone())
                        })
                        .await?;

                        debug!("GiveEndProvisioningData");

                        #[derive(Serialize)]
                        struct EndProvisioning<'t> {
                            ptm: &'t str,
                            tk: &'t str,
                        }
                        let end_provisioning = EndProvisioning {
                            ptm: apple_field(&protocol_val, "Response", "ptm")?,
                            tk: apple_field(&protocol_val, "Response", "tk")?,
                        };
                        connection
                            .send(Message::Text(
                                serde_json::to_string(&end_provisioning)?.into(),
                            ))
                            .await?;
                    }
                    ProvisionInput::ProvisioningSuccess { adi_pb } => {
                        debug!("ProvisioningSuccess");
                        let blob = general_purpose::STANDARD
                            .decode(adi_pb.trim())
                            .map_err(|_| anyhow!("Malformed Anisette registration data"))?;
                        if blob.is_empty() {
                            return Err(anyhow!("Empty Anisette registration data").into());
                        }
                        state.adi_pb = Some(blob);
                        let _ = connection.close(None).await;
                        break;
                    }
                }
            } else if data.is_close() {
                return Err(anyhow!("Anisette session ended before registration").into());
            }
        }

        Ok(())
    }
}

pub struct RemoteAnisetteProviderV3 {
    client_url: String,
    client: Option<AnisetteClient>,
    pub state: Option<AnisetteState>,
    configuration_path: PathBuf,
    serial: String,
}

impl RemoteAnisetteProviderV3 {
    pub fn new(
        url: String,
        configuration_path: PathBuf,
        serial: String,
    ) -> RemoteAnisetteProviderV3 {
        RemoteAnisetteProviderV3 {
            client_url: url,
            client: None,
            state: None,
            configuration_path,
            serial,
        }
    }
}

// Explicit consent is tied to one saved registration, never a general server URL.
// A missing marker or a new registration continues to use the upstream default.
const SIDESTORE: &str = "https://ani.sidestore.io";
fn bound_to_sidestore(marker: &str, bytes: &[u8]) -> bool {
    !bytes.is_empty() && marker.trim() == encode_hex(&Sha256::digest(bytes))
}

#[async_trait]
impl AnisetteHeadersProvider for RemoteAnisetteProviderV3 {
    async fn get_anisette_headers(
        &mut self,
        _skip_provisioning: bool,
    ) -> Result<HashMap<String, String>, AnisetteError> {
        fs::create_dir_all(&self.configuration_path)?;

        let config_path = self.configuration_path.join("state.plist");
        // Serialize cache refreshes shared by the GUI and the tray daemon.
        static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _guard = LOCK.lock().await;
        let cached = match fs::read(&config_path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let binding_path = self.configuration_path.join("sidestore-v3.sha256");
        let binding = match fs::read_to_string(&binding_path) {
            Ok(marker) => marker,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let use_bound = self.client_url == crate::DEFAULT_ANISETTE_URL_V3
            && cached
                .as_deref()
                .is_some_and(|b| bound_to_sidestore(&binding, b));
        let url = if use_bound {
            SIDESTORE
        } else {
            &self.client_url
        };
        if self.client.as_ref().is_none_or(|c| c.url != url) {
            self.client = Some(AnisetteClient::new(url.to_owned()).await?);
        }
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| anyhow!("No Anisette client"))?;
        if let Some(state) = cached
            .as_deref()
            .and_then(|b| plist::from_bytes::<AnisetteState>(b).ok())
            .filter(AnisetteState::is_provisioned)
        {
            match client.get_headers(&state).await {
                Ok(data) => {
                    self.state = Some(state);
                    return Ok(data.get_headers(self.serial.clone()));
                }
                Err(AnisetteError::AnisetteNotProvisioned) => {}
                Err(e) => return Err(e),
            }
        }
        if use_bound {
            return Err(anyhow!(
                "SideStore did not accept the saved registration. Cache kept unchanged."
            )
            .into());
        }
        // -45061 invalidates the old pair. Keep it on disk until the server
        // has actually accepted the new registration and returned valid headers.
        let mut candidate = AnisetteState::new();
        client.provision(&mut candidate).await?;
        let data = client.get_headers(&candidate).await?;
        let current = match fs::read(&config_path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if current != cached {
            return Err(
                anyhow!("Anisette cache changed during registration. Please retry.").into(),
            );
        }
        save_state(&config_path, &candidate)?;
        self.state = Some(candidate);
        Ok(data.get_headers(self.serial.clone()))
    }
}

#[cfg(test)]
mod tests {
    use crate::anisette_headers_provider::AnisetteHeadersProvider;
    use crate::remote_anisette_v3::RemoteAnisetteProviderV3;
    use crate::{AnisetteError, DEFAULT_ANISETTE_URL_V3};

    #[tokio::test]
    async fn fetch_anisette_remote_v3() -> Result<(), AnisetteError> {
        crate::tests::init_logger();

        let mut provider = RemoteAnisetteProviderV3::new(
            DEFAULT_ANISETTE_URL_V3.to_string(),
            "anisette_test".into(),
            "0".to_string(),
        );
        let headers = (&mut provider as &mut dyn AnisetteHeadersProvider)
            .get_authentication_headers()
            .await?;
        assert!(headers.contains_key("X-Apple-I-MD"));
        Ok(())
    }
}

#[cfg(test)]
mod local_patch {
    use super::*;

    #[test]
    fn rejects_web_pages_without_echoing_payload() {
        let page = b"<html>private text</html>";
        let error = parse_apple("startMachineProvisioning", 503, page)
            .unwrap_err()
            .to_string();
        assert!(error.contains("503") && error.contains("startMachineProvisioning"));
        assert!(!error.contains("private"));
        assert!(parse_apple("lookup", 200, page).is_err());
        for n in [401, 403, 404, 429, 500] {
            assert!(!transient(n));
        }
        for n in [502, 503, 504] {
            assert!(transient(n));
        }
    }

    #[test]
    fn accepts_plist_and_handles_missing_fields() {
        let doc = parse_apple("start", 200, br#"<?xml version="1.0"?><plist version="1.0"><dict><key>Response</key><dict><key>spim</key><string>hello</string></dict></dict></plist>"#).unwrap();
        assert_eq!(apple_field(&doc, "Response", "spim").unwrap(), "hello");
        assert!(apple_field(&doc, "Response", "missing").is_err());
        assert!(apple_field(&doc, "bad", "spim").is_err());
        assert!(plist::from_bytes::<AnisetteState>(br#"<?xml version="1.0"?><plist version="1.0"><dict><key>keychain_identifier</key><data>AA==</data></dict></plist>"#).is_err());
    }

    #[test]
    fn round_trip_and_preserve_previous_cache() {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&dir).unwrap();
        let path = dir.join("state.plist");
        let mut state = AnisetteState::new();
        state.adi_pb = Some(vec![1, 2, 3]);
        save_state(&path, &state).unwrap();
        let first = fs::read(&path).unwrap();
        state.adi_pb = Some(vec![4, 5, 6]);
        save_state(&path, &state).unwrap();
        let mut seen = 0;
        for item in fs::read_dir(&dir).unwrap() {
            let p = item.unwrap().path();
            if p == path {
                let loaded: AnisetteState = plist::from_file(&p).unwrap();
                assert_eq!(loaded.adi_pb, state.adi_pb);
            } else {
                assert_eq!(p.extension().unwrap(), "bak");
                assert_eq!(fs::read(&p).unwrap(), first);
            }
            fs::remove_file(p).unwrap();
            seen += 1;
        }
        assert_eq!(seen, 2);
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn provider_consent_is_scoped_to_one_cache() {
        let digest = encode_hex(&Sha256::digest(b"original"));
        assert!(bound_to_sidestore(&digest, b"original"));
        assert!(!bound_to_sidestore(&digest, b"new"));
        assert!(!bound_to_sidestore("", b"original"));
        assert!(!bound_to_sidestore(
            "https://elsewhere.invalid",
            b"original"
        ));
        assert!(!bound_to_sidestore(&digest, b""));
    }

    #[test]
    fn preserves_build_and_model() {
        let sample = "<Model> <macOS;1.2;ABC> <client>";
        let expected = "<Model> <Mac OS X;1.2;ABC> <client>";
        assert_eq!(normalize_client(sample), expected);
        assert_eq!(normalize_client(expected), expected);
    }
    #[test]
    fn service_retry_policy() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let client = Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
            for (code, extra, count) in [(503,"",2), (503,"Retry-After: 5\r\n",1), (403,"",1), (429,"",1), (302,"",1)] {
                let server = TcpListener::bind("127.0.0.1:0").unwrap();
                let url = format!("http://{}/",server.local_addr().unwrap());
                std::thread::spawn(move || {
                    for n in 0..count {
                        let (mut sock,_) = server.accept().unwrap();
                        let _ = sock.read(&mut [0;2048]).unwrap();
                        let (status, body) = if n==0 { (code,"private") } else { (200,"true") };
                        write!(sock, "HTTP/1.1 {status} Test\r\n{extra}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
                    }
                });
                let attempts = std::sync::atomic::AtomicUsize::new(0);
                let result = service_json::<bool>("mock",|| {
                    attempts.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
                    client.post(&url)
                }).await;
                assert_eq!(attempts.load(std::sync::atomic::Ordering::Relaxed),count);
                if count==2 { assert!(result.unwrap()); } else {
                    let msg=result.unwrap_err().to_string();
                    assert!(msg.contains(&code.to_string()) && !msg.contains("private"));
                }
            }
        });
    }

    #[test]
    fn loopback_retry_and_no_replay() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering};
        fn serve(replies: &'static [u16]) -> String {
            let server = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = server.local_addr().unwrap();
            std::thread::spawn(move || {
                for code in replies {
                    let (mut sock, _) = server.accept().unwrap();
                    sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                    let mut buf = [0u8; 2048];
                    sock.read(&mut buf).unwrap();
                    let body = if *code == 200 {
                        r#"<?xml version="1.0"?><plist version="1.0"><dict><key>Response</key><dict><key>spim</key><string>ok</string></dict></dict></plist>"#
                    } else {
                        "<html>test</html>"
                    };
                    write!(sock, "HTTP/1.1 {code} Test\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
                }
            });
            format!("http://{addr}/")
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let client = Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap();
            let n = AtomicUsize::new(0);
            let url = serve(&[503, 502, 200]);
            let value = apple_step("start", true, || {
                n.fetch_add(1, Ordering::SeqCst);
                client.get(&url)
            })
            .await
            .unwrap();
            assert_eq!(apple_field(&value, "Response", "spim").unwrap(), "ok");
            assert_eq!(n.swap(0, Ordering::SeqCst), 3);
            let url = serve(&[503]);
            assert!(
                apple_step("finish", false, || {
                    n.fetch_add(1, Ordering::SeqCst);
                    client.post(&url)
                })
                .await
                .is_err()
            );
            assert_eq!(n.load(Ordering::SeqCst), 1);
        });
    }
}
