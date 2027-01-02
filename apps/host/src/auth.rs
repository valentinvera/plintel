//! Pairing secrets are returned once. Only their digests go into the config.

use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::{HeaderMap, header::AUTHORIZATION};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::{Choice, ConstantTimeEq};

#[derive(Deserialize, Serialize)]
pub(crate) struct StoredToken {
  id: String,
  label: Option<String>,
  sha256: String,
  created_at_unix: u64,
}

pub(crate) fn random_id() -> io::Result<String> {
  let mut bytes = [0; 16];
  getrandom::fill(&mut bytes).map_err(io::Error::other)?;
  Ok(hex::encode(bytes))
}

fn digest(token: &str) -> String {
  hex::encode(Sha256::digest(token.as_bytes()))
}

pub(crate) fn generate(label: Option<String>) -> io::Result<(String, StoredToken)> {
  let mut bytes = [0; 32];
  getrandom::fill(&mut bytes).map_err(io::Error::other)?;
  let token = format!("plt_{}", URL_SAFE_NO_PAD.encode(bytes));
  let stored = StoredToken {
    id: random_id()?,
    label,
    sha256: digest(&token),
    created_at_unix: SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_err(io::Error::other)?
      .as_secs(),
  };
  Ok((token, stored))
}

pub(crate) fn bearer_digest(headers: &HeaderMap) -> Option<String> {
  let mut values = headers.get_all(AUTHORIZATION).iter();
  let (scheme, token) = values.next()?.to_str().ok()?.split_once(' ')?;
  if values.next().is_some() || !scheme.eq_ignore_ascii_case("Bearer") {
    return None;
  }
  let encoded = token.strip_prefix("plt_")?;
  if encoded.len() != 43 || URL_SAFE_NO_PAD.decode(encoded).is_err() {
    return None;
  }
  Some(digest(token))
}

pub(crate) fn verify(presented_digest: &str, tokens: &[StoredToken]) -> bool {
  // Check all entries, including those after a match.
  let mut matched = Choice::from(0);
  for token in tokens {
    matched |= token.sha256.as_bytes().ct_eq(presented_digest.as_bytes());
  }
  bool::from(matched)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn generates_distinct_secrets_and_checks_their_digests() {
    let (first, a) = generate(Some("laptop".into())).unwrap();
    let (second, b) = generate(None).unwrap();
    assert!(first != second);
    assert_eq!(
      URL_SAFE_NO_PAD
        .decode(first.strip_prefix("plt_").unwrap())
        .unwrap()
        .len(),
      32
    );
    assert_eq!(a.label.as_deref(), Some("laptop"));
    assert_eq!(a.sha256, hex::encode(Sha256::digest(first.as_bytes())));
    assert_ne!(a.id, b.id);
    let tokens = [a, b];
    assert!(verify(&digest(&first), &tokens));
    assert!(verify(&digest(&second), &tokens));
    assert!(!verify(&digest("wrong"), &tokens));
    assert!(!verify(&digest(&first), &[]));
  }

  #[test]
  fn requires_a_single_well_formed_bearer_header() {
    let (token, _) = generate(None).unwrap();
    let mut headers = HeaderMap::new();
    assert!(bearer_digest(&headers).is_none());
    for value in [
      "",
      "Bearer",
      "Bearer ",
      "Bearer plt_!",
      "Basic secret",
      "Bearer a b",
    ] {
      headers.insert(AUTHORIZATION, value.parse().unwrap());
      assert!(bearer_digest(&headers).is_none());
    }
    let value = format!("bearer {token}");
    headers.insert(AUTHORIZATION, value.parse().unwrap());
    assert!(bearer_digest(&headers).is_some());
    headers.append(AUTHORIZATION, value.parse().unwrap());
    assert!(bearer_digest(&headers).is_none());
  }
}
