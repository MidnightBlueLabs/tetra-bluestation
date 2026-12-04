//! [`SecretString`], a string wrapper that redacts its value in `Display` and `Debug` output.

/// Wrapper for a string that should be treated as a secret. Display and Debug will redact the actual value,
/// to prevent accidental logging of secrets.
#[derive(Clone)]
pub struct SecretString {
    pub val: String,
}

impl From<String> for SecretString {
    fn from(val: String) -> Self {
        Self { val }
    }
}

impl From<SecretString> for String {
    fn from(secret: SecretString) -> Self {
        secret.val
    }
}

impl AsRef<str> for SecretString {
    fn as_ref(&self) -> &str {
        &self.val
    }
}

impl std::fmt::Display for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "********")
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretField").field("val", &"********").finish()
    }
}
