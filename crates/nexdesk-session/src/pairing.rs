//! M1 LAN pairing and authenticated, single-use SDP messages.

use argon2::Argon2;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use nexdesk_core::SCOPED_PAIRING_VERSION;
use opaque_ke::{
    CipherSuite, ClientLogin, ClientLoginFinishParameters, ClientRegistration,
    ClientRegistrationFinishParameters, CredentialFinalization, CredentialRequest,
    CredentialResponse, Ristretto255, ServerLogin, ServerLoginParameters, ServerRegistration,
    ServerSetup, TripleDh,
};
use rand::rngs::OsRng;
#[cfg(feature = "native")]
use ring::hmac;
use ring::{aead, digest, hkdf, rand::SecureRandom};
use serde::{Deserialize, Serialize};
use sha2::Sha512;
use zeroize::Zeroizing;

const CREDENTIAL: &[u8] = b"nexdesk/lan/viewer";
const SECURITY_CREDENTIAL: &[u8] = b"nexdesk/security-password/v1";
const CONTEXT: &[u8] = b"nexdesk/lan/opaque/v1";
const CHALLENGE_LEN: usize = 16;
const OPAQUE_MESSAGE_LIMIT: usize = 1024;
const NONCE_LEN: usize = 12;
pub const SDP_LIMIT: usize = 48 * 1024;
pub const HTTP_BODY_LIMIT: usize = 80 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PairingScope {
    Legacy,
    Preview,
    Desktop,
    Collaboration,
    Directory,
}

impl PairingScope {
    fn context(self) -> &'static [u8] {
        match self {
            Self::Legacy => CONTEXT,
            Self::Preview => b"nexdesk/opaque/v2/lan/preview",
            Self::Desktop => b"nexdesk/opaque/v2/lan/desktop",
            Self::Collaboration => b"nexdesk/opaque/v2/lan/collaboration",
            Self::Directory => b"nexdesk/opaque/v2/directory",
        }
    }
}

struct Suite;

impl CipherSuite for Suite {
    type OprfCs = Ristretto255;
    type KeyExchange = TripleDh<Ristretto255, Sha512>;
    type Ksf = Argon2<'static>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum PairingError {
    #[error("enter six ASCII letters or digits")]
    InvalidCode,
    #[error("enter 6 to 24 printable ASCII characters")]
    InvalidSecurityPassword,
    #[error("peer identity did not match the trusted identity")]
    IdentityChanged,
    #[error("pairing rejected")]
    Rejected,
    #[error("invalid or unauthenticated session description")]
    InvalidSignal,
    #[error("could not generate secure randomness")]
    Randomness,
}

/// Six case-sensitive ASCII letters or digits. The value is cleared on drop.
#[derive(Clone)]
pub struct AccessCode(Zeroizing<[u8; 6]>);

impl AccessCode {
    pub fn parse(code: &[u8]) -> Result<Self, PairingError> {
        if code.len() != 6 || !code.iter().all(u8::is_ascii_alphanumeric) {
            return Err(PairingError::InvalidCode);
        }
        let mut value = Zeroizing::new([0; 6]);
        value.copy_from_slice(code);
        Ok(Self(value))
    }

    pub fn generate() -> Result<Self, PairingError> {
        const ALPHABET: &[u8; 62] =
            b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        let mut value = Zeroizing::new([0; 6]);
        let random = ring::rand::SystemRandom::new();
        for character in value.iter_mut() {
            loop {
                let mut byte = [0];
                random
                    .fill(&mut byte)
                    .map_err(|_| PairingError::Randomness)?;
                if byte[0] < 248 {
                    *character = ALPHABET[usize::from(byte[0]) % ALPHABET.len()];
                    break;
                }
            }
        }
        Ok(Self(value))
    }

    /// Only for displaying the current code in the host's local terminal.
    pub fn as_bytes(&self) -> &[u8] {
        &*self.0
    }
}

/// A connection credential is kept out of diagnostic formatting and cleared on drop.
#[derive(Clone)]
pub enum ConnectionSecret {
    Temporary(AccessCode),
    Security(Zeroizing<Vec<u8>>),
}

impl ConnectionSecret {
    pub fn parse(bytes: &[u8], kind: CredentialKind) -> Result<Self, PairingError> {
        match kind {
            CredentialKind::Temporary => AccessCode::parse(bytes).map(Self::Temporary),
            CredentialKind::Security
                if (6..=24).contains(&bytes.len()) && bytes.iter().all(u8::is_ascii_graphic) =>
            {
                Ok(Self::Security(Zeroizing::new(bytes.to_vec())))
            }
            CredentialKind::Security => Err(PairingError::InvalidSecurityPassword),
        }
    }

    pub fn from_keyring(bytes: &[u8]) -> Result<Self, PairingError> {
        if let Some(password) = bytes.strip_prefix(b"\0") {
            Self::parse(password, CredentialKind::Security)
        } else {
            Self::parse(bytes, CredentialKind::Temporary)
        }
    }

    pub fn keyring_bytes(&self) -> Zeroizing<Vec<u8>> {
        let mut value = Zeroizing::new(Vec::with_capacity(1 + self.as_bytes().len()));
        if self.kind() == CredentialKind::Security {
            value.push(0);
        }
        value.extend_from_slice(self.as_bytes());
        value
    }

    fn kind(&self) -> CredentialKind {
        match self {
            Self::Temporary(_) => CredentialKind::Temporary,
            Self::Security(_) => CredentialKind::Security,
        }
    }

    fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Temporary(code) => code.as_bytes(),
            Self::Security(password) => password,
        }
    }
}

impl From<AccessCode> for ConnectionSecret {
    fn from(code: AccessCode) -> Self {
        Self::Temporary(code)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    #[default]
    Temporary,
    Security,
}

impl CredentialKind {
    fn is_temporary(&self) -> bool {
        *self == Self::Temporary
    }

    fn identifier(self) -> &'static [u8] {
        match self {
            Self::Temporary => CREDENTIAL,
            Self::Security => SECURITY_CREDENTIAL,
        }
    }
}

/// A SHA-256 digest of the OPAQUE authenticated host public key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HostIdentity([u8; 32]);

impl HostIdentity {
    fn of(public_key: &[u8]) -> Self {
        let mut identity = [0; 32];
        identity.copy_from_slice(digest::digest(&digest::SHA256, public_key).as_ref());
        Self(identity)
    }
}

impl std::fmt::Display for HostIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&BASE64.encode(self.0))
    }
}

impl std::str::FromStr for HostIdentity {
    type Err = PairingError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let identity = decode(text.trim(), 32)?
            .try_into()
            .map_err(|_| PairingError::IdentityChanged)?;
        Ok(Self(identity))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    pub message: String,
    #[serde(default, skip_serializing_if = "CredentialKind::is_temporary")]
    pub credential: CredentialKind,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginChallenge {
    pub id: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof_version: Option<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginConfirmation {
    pub id: String,
    pub message: String,
    pub offer: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginProof {
    pub id: String,
    pub message: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtectedOffer {
    pub id: String,
    pub offer: String,
}

impl LoginConfirmation {
    pub fn split(self) -> (LoginProof, ProtectedOffer) {
        let Self { id, message, offer } = self;
        (
            LoginProof {
                id: id.clone(),
                message,
            },
            ProtectedOffer { id, offer },
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtectedAnswer {
    pub answer: String,
}

/// Holds the locally enrolled credential record. Registration is never exposed over LAN.
pub struct HostPairing {
    setup: ServerSetup<Suite>,
    credential: ServerRegistration<Suite>,
    identity: HostIdentity,
    kind: CredentialKind,
}

pub struct PendingLogin {
    login: ServerLogin<Suite>,
    id: [u8; CHALLENGE_LEN],
    scope: PairingScope,
    identity: HostIdentity,
}

pub struct AuthenticatedLogin {
    id: String,
    keys: PairingKeys,
}

struct PairingKeys {
    offer: SignalKey,
    answer: SignalKey,
    #[cfg(feature = "native")]
    binding: Option<ControllerBinding>,
    #[cfg(feature = "native")]
    native: Option<NativeSessionKey>,
}

impl PairingKeys {
    fn new(
        session_key: &[u8],
        id: &[u8; CHALLENGE_LEN],
        scope: PairingScope,
        _host: HostIdentity,
    ) -> Result<Self, PairingError> {
        Ok(Self {
            offer: SignalKey::derive(session_key, id, b"offer", scope)?,
            answer: SignalKey::derive(session_key, id, b"answer", scope)?,
            #[cfg(feature = "native")]
            binding: (scope != PairingScope::Legacy)
                .then(|| ControllerBinding::new(session_key, _host)),
            #[cfg(feature = "native")]
            native: Some(NativeSessionKey::derive(session_key, id, scope)?),
        })
    }
}

/// Key material exported locally from the authenticated OPAQUE session.
#[cfg(feature = "native")]
#[derive(Clone)]
pub struct NativeSessionKey {
    pub master: Zeroizing<[u8; 32]>,
    pub session_id: u32,
}

#[cfg(feature = "native")]
impl NativeSessionKey {
    fn derive(
        session_key: &[u8],
        id: &[u8; CHALLENGE_LEN],
        scope: PairingScope,
    ) -> Result<Self, PairingError> {
        let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, scope.context());
        let prk = salt.extract(session_key);
        let context = [b"nexdesk/nmp/v1/master".as_slice(), id.as_slice()];
        let mut master = Zeroizing::new([0; 32]);
        prk.expand(&context, &aead::CHACHA20_POLY1305)
            .and_then(|output| output.fill(&mut *master))
            .map_err(|_| PairingError::InvalidSignal)?;
        Ok(Self {
            master,
            session_id: u32::from_be_bytes([id[0], id[1], id[2], id[3]]),
        })
    }
}

/// A dedicated exporter for proving controller identity on this OPAQUE session.
#[cfg(feature = "native")]
pub struct ControllerBinding(Zeroizing<[u8; 32]>);

#[cfg(feature = "native")]
impl ControllerBinding {
    pub(crate) fn new(session_key: &[u8], host: HostIdentity) -> Self {
        let key = hmac::Key::new(hmac::HMAC_SHA256, session_key);
        let mut context = hmac::Context::with_key(&key);
        context.update(b"nexdesk/controller binding/v2\0");
        context.update(&host.0);
        let mut binding = Zeroizing::new([0; 32]);
        binding.copy_from_slice(context.sign().as_ref());
        Self(binding)
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        &*self.0
    }
}

impl HostPairing {
    pub fn enroll(code: &AccessCode) -> Result<Self, PairingError> {
        let mut rng = OsRng;
        Self::register(
            code.as_bytes(),
            ServerSetup::new(&mut rng),
            CredentialKind::Temporary,
        )
    }

    pub fn from_setup(code: &AccessCode, bytes: &[u8]) -> Result<Self, PairingError> {
        let setup = ServerSetup::deserialize(bytes).map_err(|_| PairingError::Rejected)?;
        Self::register(code.as_bytes(), setup, CredentialKind::Temporary)
    }

    pub fn export_setup(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(self.setup.serialize().to_vec())
    }

    pub fn enroll_security(&self, password: &ConnectionSecret) -> Result<Self, PairingError> {
        if password.kind() != CredentialKind::Security {
            return Err(PairingError::InvalidSecurityPassword);
        }
        let setup = ServerSetup::new_with_key_pair(&mut OsRng, self.setup.keypair().clone());
        Self::register(password.as_bytes(), setup, CredentialKind::Security)
    }

    pub fn export_security(&self) -> Result<Zeroizing<Vec<u8>>, PairingError> {
        if self.kind != CredentialKind::Security {
            return Err(PairingError::Rejected);
        }
        let setup = Zeroizing::new(self.setup.serialize());
        let credential = Zeroizing::new(self.credential.serialize());
        let mut record = Zeroizing::new(Vec::with_capacity(1 + setup.len() + credential.len()));
        record.push(1);
        record.extend_from_slice(&setup);
        record.extend_from_slice(&credential);
        Ok(record)
    }

    pub fn restore_security(&self, record: &[u8]) -> Result<Self, PairingError> {
        let setup_size = Zeroizing::new(self.setup.serialize()).len();
        let record = record.strip_prefix(&[1]).ok_or(PairingError::Rejected)?;
        let (setup, credential) = record
            .split_at_checked(setup_size)
            .ok_or(PairingError::Rejected)?;
        let setup = ServerSetup::<Suite>::deserialize(setup).map_err(|_| PairingError::Rejected)?;
        let identity = HostIdentity::of(&setup.keypair().public().serialize());
        if identity != self.identity {
            return Err(PairingError::IdentityChanged);
        }
        let credential =
            ServerRegistration::deserialize(credential).map_err(|_| PairingError::Rejected)?;
        Ok(Self {
            setup,
            credential,
            identity,
            kind: CredentialKind::Security,
        })
    }

    fn register(
        password: &[u8],
        setup: ServerSetup<Suite>,
        kind: CredentialKind,
    ) -> Result<Self, PairingError> {
        let mut rng = OsRng;
        let client = ClientRegistration::<Suite>::start(&mut rng, password)
            .map_err(|_| PairingError::Rejected)?;
        let server = ServerRegistration::start(&setup, client.message, kind.identifier())
            .map_err(|_| PairingError::Rejected)?;
        let registration = client
            .state
            .finish(
                &mut rng,
                password,
                server.message,
                ClientRegistrationFinishParameters::default(),
            )
            .map_err(|_| PairingError::Rejected)?;
        let credential = ServerRegistration::finish(registration.message);
        let identity = HostIdentity::of(&setup.keypair().public().serialize());
        Ok(Self {
            setup,
            credential,
            identity,
            kind,
        })
    }

    pub fn identity(&self) -> HostIdentity {
        self.identity
    }

    pub fn start(
        &self,
        request: LoginRequest,
    ) -> Result<(PendingLogin, LoginChallenge), PairingError> {
        self.start_in(request, PairingScope::Legacy)
    }

    pub fn start_in(
        &self,
        request: LoginRequest,
        scope: PairingScope,
    ) -> Result<(PendingLogin, LoginChallenge), PairingError> {
        if request.credential != self.kind {
            return Err(PairingError::Rejected);
        }
        let request =
            CredentialRequest::deserialize(&decode(&request.message, OPAQUE_MESSAGE_LIMIT)?)
                .map_err(|_| PairingError::Rejected)?;
        let mut id = [0; CHALLENGE_LEN];
        ring::rand::SystemRandom::new()
            .fill(&mut id)
            .map_err(|_| PairingError::Randomness)?;
        let result = ServerLogin::start(
            &mut OsRng,
            &self.setup,
            Some(self.credential.clone()),
            request,
            self.kind.identifier(),
            server_parameters(scope),
        )
        .map_err(|_| PairingError::Rejected)?;
        Ok((
            PendingLogin {
                login: result.state,
                id,
                scope,
                identity: self.identity,
            },
            LoginChallenge {
                id: BASE64.encode(id),
                message: BASE64.encode(result.message.serialize()),
                proof_version: (scope != PairingScope::Legacy).then_some(SCOPED_PAIRING_VERSION),
            },
        ))
    }
}

impl PendingLogin {
    /// Consumes the challenge. The offer is available only after key confirmation.
    pub fn accept(self, request: LoginConfirmation) -> Result<(String, SignalKey), PairingError> {
        let (proof, offer) = request.split();
        self.authenticate(proof)?.open(offer)
    }

    pub fn authenticate(self, request: LoginProof) -> Result<AuthenticatedLogin, PairingError> {
        if request.id != BASE64.encode(self.id) {
            return Err(PairingError::Rejected);
        }
        let message =
            CredentialFinalization::deserialize(&decode(&request.message, OPAQUE_MESSAGE_LIMIT)?)
                .map_err(|_| PairingError::Rejected)?;
        let result = self
            .login
            .finish(message, server_parameters(self.scope))
            .map_err(|_| PairingError::Rejected)?;
        let session_key = Zeroizing::new(result.session_key);
        Ok(AuthenticatedLogin {
            id: request.id,
            keys: PairingKeys::new(&session_key[..], &self.id, self.scope, self.identity)?,
        })
    }
}

impl AuthenticatedLogin {
    #[cfg(feature = "native")]
    pub fn native_session_key(&self) -> Option<NativeSessionKey> {
        self.keys.native.clone()
    }

    pub fn scoped(&self) -> bool {
        self.keys.offer.scope != PairingScope::Legacy
    }

    pub fn open(self, offer: ProtectedOffer) -> Result<(String, SignalKey), PairingError> {
        if offer.id != self.id {
            return Err(PairingError::Rejected);
        }
        Ok((self.keys.offer.open(&offer.offer)?, self.keys.answer))
    }

    #[cfg(feature = "native")]
    pub fn open_bound(
        self,
        offer: ProtectedOffer,
    ) -> Result<(String, SignalKey, Option<ControllerBinding>), PairingError> {
        if offer.id != self.id {
            return Err(PairingError::Rejected);
        }
        Ok((
            self.keys.offer.open(&offer.offer)?,
            self.keys.answer,
            self.keys.binding,
        ))
    }
}

pub struct ClientPairing {
    login: ClientLogin<Suite>,
    code: ConnectionSecret,
    scope: PairingScope,
}

pub struct ClientConfirmation {
    proof: LoginProof,
    keys: PairingKeys,
    pub identity: HostIdentity,
}

impl ClientConfirmation {
    #[cfg(feature = "native")]
    pub fn native_session_key(&self) -> Option<NativeSessionKey> {
        self.keys.native.clone()
    }

    pub fn proof(&self) -> &LoginProof {
        &self.proof
    }

    #[cfg(feature = "native")]
    pub fn binding(&self) -> Option<&ControllerBinding> {
        self.keys.binding.as_ref()
    }

    pub fn seal(self, offer: &str) -> Result<(LoginConfirmation, SignalKey), PairingError> {
        Ok((
            LoginConfirmation {
                id: self.proof.id,
                message: self.proof.message,
                offer: self.keys.offer.seal(offer)?,
            },
            self.keys.answer,
        ))
    }
}

impl ClientPairing {
    pub fn start(code: AccessCode) -> Result<(Self, LoginRequest), PairingError> {
        Self::start_in(code, PairingScope::Legacy)
    }

    pub fn start_in(
        code: impl Into<ConnectionSecret>,
        scope: PairingScope,
    ) -> Result<(Self, LoginRequest), PairingError> {
        let code = code.into();
        let credential = code.kind();
        let result =
            ClientLogin::start(&mut OsRng, code.as_bytes()).map_err(|_| PairingError::Rejected)?;
        Ok((
            Self {
                login: result.state,
                code,
                scope,
            },
            LoginRequest {
                message: BASE64.encode(result.message.serialize()),
                credential,
            },
        ))
    }

    pub fn confirm(
        self,
        challenge: LoginChallenge,
        trusted_host: Option<HostIdentity>,
        offer: &str,
    ) -> Result<(LoginConfirmation, SignalKey, HostIdentity), PairingError> {
        let authenticated = self.authenticate(challenge, trusted_host)?;
        let identity = authenticated.identity;
        let (confirmation, answer) = authenticated.seal(offer)?;
        Ok((confirmation, answer, identity))
    }

    pub fn authenticate(
        self,
        challenge: LoginChallenge,
        trusted_host: Option<HostIdentity>,
    ) -> Result<ClientConfirmation, PairingError> {
        let scope = match challenge.proof_version {
            None => PairingScope::Legacy,
            Some(SCOPED_PAIRING_VERSION) if self.scope != PairingScope::Legacy => self.scope,
            _ => return Err(PairingError::Rejected),
        };
        let id: [u8; CHALLENGE_LEN] = decode(&challenge.id, CHALLENGE_LEN)?
            .try_into()
            .map_err(|_| PairingError::Rejected)?;
        let response =
            CredentialResponse::deserialize(&decode(&challenge.message, OPAQUE_MESSAGE_LIMIT)?)
                .map_err(|_| PairingError::Rejected)?;
        let result = self
            .login
            .finish(
                &mut OsRng,
                self.code.as_bytes(),
                response,
                ClientLoginFinishParameters::new(Some(scope.context()), Default::default(), None),
            )
            .map_err(|_| PairingError::Rejected)?;
        let identity = HostIdentity::of(&result.server_s_pk.serialize());
        if trusted_host.is_some_and(|expected| expected != identity) {
            return Err(PairingError::IdentityChanged);
        }
        let session_key = Zeroizing::new(result.session_key);
        Ok(ClientConfirmation {
            proof: LoginProof {
                id: challenge.id,
                message: BASE64.encode(result.message.serialize()),
            },
            keys: PairingKeys::new(&session_key[..], &id, scope, identity)?,
            identity,
        })
    }
}

/// A direction-specific key used once for a complete SDP description, including its fingerprint.
pub struct SignalKey {
    key: aead::LessSafeKey,
    scope: PairingScope,
}

impl SignalKey {
    fn derive(
        session_key: &[u8],
        id: &[u8; CHALLENGE_LEN],
        label: &[u8],
        scope: PairingScope,
    ) -> Result<Self, PairingError> {
        let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, scope.context());
        let prk = salt.extract(session_key);
        let info = [label, id.as_slice()];
        let mut key = Zeroizing::new([0; 32]);
        prk.expand(&info, &aead::CHACHA20_POLY1305)
            .and_then(|output| output.fill(&mut *key))
            .map_err(|_| PairingError::InvalidSignal)?;
        let key = aead::UnboundKey::new(&aead::CHACHA20_POLY1305, &*key)
            .map_err(|_| PairingError::InvalidSignal)?;
        Ok(Self {
            key: aead::LessSafeKey::new(key),
            scope,
        })
    }

    pub fn seal(self, sdp: &str) -> Result<String, PairingError> {
        if sdp.is_empty() || sdp.len() > SDP_LIMIT {
            return Err(PairingError::InvalidSignal);
        }
        let mut nonce = [0; NONCE_LEN];
        ring::rand::SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| PairingError::Randomness)?;
        let mut ciphertext = sdp.as_bytes().to_vec();
        self.key
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(self.scope.context()),
                &mut ciphertext,
            )
            .map_err(|_| PairingError::InvalidSignal)?;
        let mut message = nonce.to_vec();
        message.extend_from_slice(&ciphertext);
        Ok(BASE64.encode(message))
    }

    pub fn open(self, message: &str) -> Result<String, PairingError> {
        let mut message = Zeroizing::new(
            decode(message, NONCE_LEN + SDP_LIMIT + aead::MAX_TAG_LEN)
                .map_err(|_| PairingError::InvalidSignal)?,
        );
        if message.len() <= NONCE_LEN {
            return Err(PairingError::InvalidSignal);
        }
        let (nonce, ciphertext) = message.split_at_mut(NONCE_LEN);
        let nonce = aead::Nonce::try_assume_unique_for_key(nonce)
            .map_err(|_| PairingError::InvalidSignal)?;
        let plaintext = self
            .key
            .open_in_place(nonce, aead::Aad::from(self.scope.context()), ciphertext)
            .map_err(|_| PairingError::InvalidSignal)?;
        std::str::from_utf8(plaintext)
            .map(str::to_owned)
            .map_err(|_| PairingError::InvalidSignal)
    }
}

fn decode(input: &str, max_bytes: usize) -> Result<Vec<u8>, PairingError> {
    if input.len() > (max_bytes * 4).div_ceil(3) {
        return Err(PairingError::Rejected);
    }
    let decoded = BASE64.decode(input).map_err(|_| PairingError::Rejected)?;
    if decoded.len() > max_bytes {
        return Err(PairingError::Rejected);
    }
    Ok(decoded)
}

fn server_parameters(scope: PairingScope) -> ServerLoginParameters<'static, 'static> {
    ServerLoginParameters {
        context: Some(scope.context()),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &[u8] = b"a0Z9b2";

    #[test]
    fn security_registration_preserves_identity_and_is_separate_from_temporary()
    -> Result<(), PairingError> {
        let temporary = HostPairing::enroll(&AccessCode::parse(CODE)?)?;
        // A six-character alphanumeric security password still uses its own OPAQUE record.
        let password = ConnectionSecret::parse(b"B9c2sA", CredentialKind::Security)?;
        let record = temporary.enroll_security(&password)?.export_security()?;
        assert!(!record.windows(6).any(|window| window == b"B9c2sA"));
        let rotated =
            HostPairing::from_setup(&AccessCode::parse(b"Z5Ta9p")?, &temporary.export_setup())?;
        let security = rotated.restore_security(&record)?;
        assert_eq!(security.identity(), temporary.identity());
        let scope = PairingScope::Collaboration;
        let remembered = ConnectionSecret::from_keyring(&password.keyring_bytes())?;
        let (client, request) = ClientPairing::start_in(remembered, scope)?;
        assert_eq!(request.credential, CredentialKind::Security);
        let (pending, challenge) = security.start_in(request, scope)?;
        let (proof, _, _) = client.confirm(challenge, Some(temporary.identity()), "offer")?;
        assert_eq!(pending.accept(proof)?.0, "offer");

        let wrong = ConnectionSecret::parse(CODE, CredentialKind::Security)?;
        let (client, request) = ClientPairing::start_in(wrong, scope)?;
        let (_, challenge) = security.start_in(request, scope)?;
        assert!(client.authenticate(challenge, None).is_err());
        let (_, request) = ClientPairing::start(AccessCode::parse(CODE)?)?;
        assert_eq!(
            serde_json::to_value(&request)
                .unwrap()
                .as_object()
                .unwrap()
                .len(),
            1
        );
        assert!(security.start(request).is_err());
        let other = HostPairing::enroll(&AccessCode::parse(CODE)?)?;
        assert!(matches!(
            other.restore_security(&record),
            Err(PairingError::IdentityChanged)
        ));
        Ok(())
    }

    #[test]
    fn a_scoped_controller_can_pair_with_a_legacy_host() -> Result<(), PairingError> {
        let host = HostPairing::enroll(&AccessCode::parse(CODE)?)?;
        let (client, request) =
            ClientPairing::start_in(AccessCode::parse(CODE)?, PairingScope::Collaboration)?;
        let (pending, challenge) = host.start(request)?;
        assert!(challenge.proof_version.is_none());
        let paired = client.authenticate(challenge, Some(host.identity()))?;
        #[cfg(feature = "native")]
        assert!(paired.binding().is_none());
        let (confirmation, _) = paired.seal("legacy offer")?;
        assert_eq!(pending.accept(confirmation)?.0, "legacy offer");
        Ok(())
    }

    #[cfg(feature = "native")]
    #[test]
    fn legacy_directory_pairing_exports_the_same_native_key_separate_from_signaling()
    -> Result<(), PairingError> {
        let host = HostPairing::enroll(&AccessCode::parse(CODE)?)?;
        let (client, request) =
            ClientPairing::start_in(AccessCode::parse(CODE)?, PairingScope::Directory)?;
        let (pending, challenge) = host.start(request)?;
        assert!(challenge.proof_version.is_none());
        let client = client.authenticate(challenge, Some(host.identity()))?;
        assert!(client.binding().is_none());
        let client_native = client
            .native_session_key()
            .expect("legacy controller exporter");
        let (confirmation, answer_key) = client.seal("legacy directory offer")?;
        let (proof, offer) = confirmation.split();
        let host = pending.authenticate(proof)?;
        assert!(!host.scoped());
        let host_native = host.native_session_key().expect("legacy host exporter");
        assert_eq!(client_native.session_id, host_native.session_id);
        assert!(client_native.master.as_ref() == host_native.master.as_ref());

        // Try the Native UDP master against both encrypted SDP directions with
        // the original signaling scope and associated data.
        let open_with_native_master = |message: &str| {
            let key =
                aead::UnboundKey::new(&aead::CHACHA20_POLY1305, client_native.master.as_ref())
                    .expect("32-byte native master key");
            SignalKey {
                key: aead::LessSafeKey::new(key),
                scope: PairingScope::Legacy,
            }
            .open(message)
        };
        assert_eq!(
            open_with_native_master(&offer.offer),
            Err(PairingError::InvalidSignal)
        );
        let (description, reply) = host.open(offer)?;
        assert_eq!(description, "legacy directory offer");
        let answer = reply.seal("legacy directory answer")?;
        assert_eq!(
            open_with_native_master(&answer),
            Err(PairingError::InvalidSignal)
        );
        assert_eq!(answer_key.open(&answer)?, "legacy directory answer");
        Ok(())
    }

    #[test]
    fn scoped_proofs_are_checked_before_opening_the_offer() -> Result<(), PairingError> {
        let host = HostPairing::enroll(&AccessCode::parse(CODE)?)?;
        let (client, request) =
            ClientPairing::start_in(AccessCode::parse(CODE)?, PairingScope::Directory)?;
        let (pending, challenge) = host.start_in(request, PairingScope::Directory)?;
        assert_eq!(challenge.proof_version, Some(SCOPED_PAIRING_VERSION));
        let paired = client.authenticate(challenge, Some(host.identity()))?;
        let (sealed, key) = paired.seal("directory offer")?;
        let (proof, offer) = sealed.split();
        let verified = pending.authenticate(proof)?;
        assert!(verified.scoped());
        let (offer, reply) = verified.open(offer)?;
        assert_eq!(offer, "directory offer");
        assert_eq!(
            key.open(&reply.seal("directory answer")?)?,
            "directory answer"
        );

        let (client, request) =
            ClientPairing::start_in(AccessCode::parse(CODE)?, PairingScope::Desktop)?;
        let (_, challenge) = host.start_in(request, PairingScope::Collaboration)?;
        assert!(
            client
                .authenticate(challenge, Some(host.identity()))
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn verifies_host_and_both_descriptions() -> Result<(), PairingError> {
        let host = HostPairing::enroll(&AccessCode::parse(CODE)?)?;
        let (client, request) = ClientPairing::start(AccessCode::parse(CODE)?)?;
        let (pending, challenge) = host.start(request)?;
        let (confirmation, answer_key, identified) =
            client.confirm(challenge, Some(host.identity()), "offer fingerprint value")?;
        assert_eq!(identified, host.identity());
        let (offer, answer) = pending.accept(confirmation)?;
        assert_eq!(offer, "offer fingerprint value");
        assert_eq!(
            answer_key.open(&answer.seal("answer fingerprint value")?)?,
            "answer fingerprint value"
        );
        Ok(())
    }

    #[test]
    fn rejects_wrong_code_and_changed_device() -> Result<(), PairingError> {
        let host = HostPairing::enroll(&AccessCode::parse(CODE)?)?;
        let (wrong, request) = ClientPairing::start(AccessCode::parse(b"a0Z9b3")?)?;
        let (_, challenge) = host.start(request)?;
        assert!(matches!(
            wrong.confirm(challenge, None, "offer"),
            Err(PairingError::Rejected)
        ));
        let (client, request) = ClientPairing::start(AccessCode::parse(CODE)?)?;
        let (_, challenge) = host.start(request)?;
        assert!(matches!(
            client.confirm(challenge, Some(HostIdentity([0; 32])), "offer"),
            Err(PairingError::IdentityChanged)
        ));
        Ok(())
    }

    #[test]
    fn rejects_modified_sdp_and_wrong_direction() -> Result<(), PairingError> {
        let host = HostPairing::enroll(&AccessCode::parse(CODE)?)?;
        let (client, request) = ClientPairing::start(AccessCode::parse(CODE)?)?;
        let (pending, challenge) = host.start(request)?;
        let (mut confirmation, answer, _) = client.confirm(challenge, None, "fingerprint")?;
        let mut corrupted = decode(&confirmation.offer, SDP_LIMIT)?;
        let last = corrupted.len() - 1;
        corrupted[last] ^= 1;
        assert!(matches!(
            answer.open(&confirmation.offer),
            Err(PairingError::InvalidSignal)
        ));
        confirmation.offer = BASE64.encode(corrupted);
        assert!(matches!(
            pending.accept(confirmation),
            Err(PairingError::InvalidSignal)
        ));
        Ok(())
    }

    #[test]
    fn restored_setup_survives_password_rotation() -> Result<(), PairingError> {
        let original = HostPairing::enroll(&AccessCode::parse(CODE)?)?;
        let setup = original.export_setup();
        let replacement = b"9aD0e3";
        let restored = HostPairing::from_setup(&AccessCode::parse(replacement)?, &setup)?;
        assert_eq!(original.identity(), restored.identity());
        let (client, request) = ClientPairing::start(AccessCode::parse(replacement)?)?;
        let (pending, challenge) = restored.start(request)?;
        let (proof, _, _) = client.confirm(challenge, Some(original.identity()), "offer")?;
        assert_eq!(pending.accept(proof)?.0, "offer");
        let (client, request) = ClientPairing::start(AccessCode::parse(CODE)?)?;
        let (_, challenge) = restored.start(request)?;
        assert!(matches!(
            client.confirm(challenge, None, "offer"),
            Err(PairingError::Rejected)
        ));
        Ok(())
    }
}
