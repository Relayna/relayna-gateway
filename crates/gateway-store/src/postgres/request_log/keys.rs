//! Authenticated originals with explicit rotation. Keys are provided by the
//! deployment, never by the settings API or the database.
use base64::{engine::general_purpose::STANDARD, Engine};
use gateway_core::{request_log::Side, GatewayError, GatewayResult};
use gateway_time::Timestamp;
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::Deserialize;
use std::collections::HashMap;
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    active: String,
    keys: HashMap<String, String>,
}

pub struct KeyRing {
    active: String,
    keys: HashMap<String, aead::LessSafeKey>,
}

pub(super) struct Binding {
    pub id: Uuid,
    pub side: Side,
    pub revision: i64,
    pub expires: Timestamp,
}

impl Binding {
    fn aad(&self, kid: &str) -> aead::Aad<Vec<u8>> {
        aead::Aad::from(
            format!(
                "relayna/request-log/v1/{kid}/{}/{}/{}/{}",
                self.id,
                self.side.name(),
                self.revision,
                self.expires.unix_timestamp()
            )
            .into_bytes(),
        )
    }
}

impl KeyRing {
    pub fn parse(bytes: &[u8]) -> GatewayResult<Self> {
        let Config { active, keys } =
            serde_json::from_slice(bytes).map_err(|_| GatewayError::InvalidConfiguration)?;
        if !keys.contains_key(&active) || keys.len() > 16 {
            return Err(GatewayError::InvalidConfiguration);
        }
        let mut result = Self {
            active,
            keys: HashMap::new(),
        };
        for (name, text) in keys {
            let text = Zeroizing::new(text);
            if name.is_empty()
                || name.len() > 48
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(GatewayError::InvalidConfiguration);
            }
            let bytes = Zeroizing::new(
                STANDARD
                    .decode(text.as_bytes())
                    .map_err(|_| GatewayError::InvalidConfiguration)?,
            );
            let key = aead::UnboundKey::new(&aead::AES_256_GCM, &bytes)
                .map_err(|_| GatewayError::InvalidConfiguration)?;
            result.keys.insert(name, aead::LessSafeKey::new(key));
        }
        Ok(result)
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        self.keys.contains_key(name)
    }

    pub(super) fn seal(
        &self,
        binding: &Binding,
        mut bytes: Zeroizing<Vec<u8>>,
    ) -> Option<(&str, Vec<u8>)> {
        let mut nonce = [0; aead::NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).ok()?;
        self.keys
            .get(&self.active)?
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                binding.aad(&self.active),
                &mut *bytes,
            )
            .ok()?;
        let mut result = Vec::with_capacity(nonce.len() + bytes.len());
        result.extend_from_slice(&nonce);
        result.extend_from_slice(&bytes);
        Some((&self.active, result))
    }

    pub(super) fn open(
        &self,
        kid: &str,
        binding: &Binding,
        bytes: Vec<u8>,
    ) -> Option<serde_json::Value> {
        let mut bytes = Zeroizing::new(bytes);
        let (nonce, body) = bytes.split_at_mut_checked(aead::NONCE_LEN)?;
        let data = self
            .keys
            .get(kid)?
            .open_in_place(
                aead::Nonce::try_assume_unique_for_key(nonce).ok()?,
                binding.aad(kid),
                body,
            )
            .ok()?;
        serde_json::from_slice(data).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotation_and_authenticated_binding() {
        let mut a = [0; 32];
        let mut b = [0; 32];
        let rng = SystemRandom::new();
        rng.fill(&mut a).unwrap();
        rng.fill(&mut b).unwrap();
        let key = |name: &str| {
            KeyRing::parse(serde_json::json!({"active":name,"keys":{"a":STANDARD.encode(a),"b":STANDARD.encode(b)}}).to_string().as_bytes())
        };
        let old = key("a").unwrap();
        let new = key("b").unwrap();
        let mut binding = Binding {
            id: Uuid::new_v4(),
            side: Side::Request,
            revision: 1,
            expires: Timestamp::now(),
        };
        let (kid, bytes) = old
            .seal(&binding, Zeroizing::new(b"1234".to_vec()))
            .unwrap();
        assert_eq!(new.open(kid, &binding, bytes.clone()), Some(1234.into()));
        assert!(new.open("b", &binding, bytes.clone()).is_none());
        assert!(new.open("missing", &binding, bytes.clone()).is_none());
        assert!(new.open("a", &binding, vec![]).is_none());
        binding.side = Side::Response;
        assert!(new.open(kid, &binding, bytes.clone()).is_none());
        binding.side = Side::Request;
        binding.id = Uuid::new_v4();
        assert!(new.open(kid, &binding, bytes).is_none());
        assert!(key("absent").is_err());
        for s in [
            r#"{}"#,
            r#"{"active":"a","keys":{"a":"QQ=="}}"#,
            r#"{"active":"!","keys":{"!":"?"}}"#,
            r#"{"active":"a","keys":{"a":"?"}}"#,
        ] {
            assert!(KeyRing::parse(s.as_bytes()).is_err());
        }
    }
}
