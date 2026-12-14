use aes_siv::KeyInit;
use aes_siv::siv::Aes256Siv;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use sha2::Sha256;

#[cfg(test)]
mod tests;

const SEALED: &str = "enc1:";
const TOKEN: &str = "siv1:";
const NONCE_BYTES: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SecretKey([u8; 32]);

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SecretKey(..)")
    }
}

impl std::str::FromStr for SecretKey {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let bytes: Vec<u8> = (0..text.len())
            .step_by(2)
            .map(|index| {
                text.get(index..index + 2)
                    .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            })
            .collect::<Option<_>>()
            .ok_or(())?;
        bytes.try_into().map(Self).map_err(drop)
    }
}

#[derive(Clone)]
pub struct Vault {
    key: [u8; 64],
}

impl Vault {
    #[must_use]
    pub fn new(master: SecretKey) -> Self {
        let derive = |label: &[u8]| {
            let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(&master.0)
                .expect("HMAC accepts any key length");
            mac.update(label);
            mac.finalize().into_bytes()
        };
        let mut key = [0_u8; 64];
        key[..32].copy_from_slice(&derive(b"dian-server secrets authentication"));
        key[32..].copy_from_slice(&derive(b"dian-server secrets encryption"));
        Self { key }
    }

    fn cipher(&self) -> Aes256Siv {
        Aes256Siv::new_from_slice(&self.key).expect("a 64-byte AES-SIV key")
    }

    #[must_use]
    pub fn seal(&self, plaintext: &str) -> String {
        let mut nonce = [0_u8; NONCE_BYTES];
        getrandom::fill(&mut nonce).expect("the operating system provides randomness");
        let sealed = self
            .cipher()
            .encrypt([nonce.as_slice()], plaintext.as_bytes())
            .expect("AES-SIV seals any plaintext");
        format!(
            "{SEALED}{}",
            URL_SAFE_NO_PAD.encode([nonce.as_slice(), &sealed].concat())
        )
    }

    #[must_use]
    pub fn open(&self, stored: &str) -> Option<String> {
        let Some(encoded) = stored.strip_prefix(SEALED) else {
            return Some(stored.to_owned());
        };
        let bytes = URL_SAFE_NO_PAD.decode(encoded).ok()?;
        let (nonce, sealed) = bytes.split_at_checked(NONCE_BYTES)?;
        String::from_utf8(self.cipher().decrypt([nonce], sealed).ok()?).ok()
    }

    #[must_use]
    pub fn token_key(&self, token: &str) -> String {
        let sealed = self
            .cipher()
            .encrypt::<[&[u8]; 0], &[u8]>([], token.as_bytes())
            .expect("AES-SIV seals any token");
        format!("{TOKEN}{}", URL_SAFE_NO_PAD.encode(sealed))
    }

    #[must_use]
    pub fn reveal_token(&self, stored: &str) -> Option<String> {
        let bytes = URL_SAFE_NO_PAD.decode(stored.strip_prefix(TOKEN)?).ok()?;
        String::from_utf8(
            self.cipher()
                .decrypt::<[&[u8]; 0], &[u8]>([], &bytes)
                .ok()?,
        )
        .ok()
    }

    #[must_use]
    pub fn sign(&self, message: &str) -> String {
        let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(&self.key[..32])
            .expect("HMAC accepts any key length");
        mac.update(message.as_bytes());
        crate::access::hex(&mac.finalize().into_bytes())
    }

    #[must_use]
    pub fn verify(&self, message: &str, signature: &str) -> bool {
        crate::access::same_secret(&self.sign(message), signature)
    }

    #[must_use]
    pub fn is_token_key(value: &str) -> bool {
        value.starts_with(TOKEN)
    }
}
