// SPDX-License-Identifier: Apache-2.0
//! Canonical cross-platform error domain model (`schema_version = 1`).
//!
//! Provides a single authoritative Rust representation for domain, protocol,
//! storage, and upstream errors across CLI/TUI, Web/HTTP, Daemon, and C ABI / JNI FFI.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Schema version for `CanonicalError` wire payloads.
pub const CANONICAL_ERROR_SCHEMA_VERSION: u8 = 1;

fn default_schema_version() -> u8 {
    CANONICAL_ERROR_SCHEMA_VERSION
}

/// High-level semantic category for a `CanonicalError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCategory {
    Validation,
    Auth,
    NotFound,
    Conflict,
    RateLimit,
    Upstream,
    Network,
    Cancelled,
    Storage,
    Internal,
}

impl ErrorCategory {
    /// Default HTTP status code for this error category.
    pub const fn default_http_status(self) -> u16 {
        match self {
            Self::Validation => 400,
            Self::Auth => 401,
            Self::NotFound => 404,
            Self::Conflict => 409,
            Self::RateLimit => 429,
            Self::Upstream => 502,
            Self::Network => 503,
            Self::Cancelled => 499,
            Self::Storage | Self::Internal => 500,
        }
    }

    /// Default retryability hint for this error category.
    pub const fn default_retryable(self) -> bool {
        matches!(self, Self::RateLimit | Self::Upstream | Self::Network)
    }

    /// Default client recovery action for this error category.
    pub const fn default_recovery_action(self) -> RecoveryAction {
        match self {
            Self::Validation => RecoveryAction::EditAndRetry,
            Self::Auth => RecoveryAction::Reauthenticate,
            Self::NotFound | Self::Conflict => RecoveryAction::RefreshState,
            Self::RateLimit => RecoveryAction::WaitAndRetry,
            Self::Upstream | Self::Storage | Self::Internal => RecoveryAction::Retry,
            Self::Network => RecoveryAction::CheckNetwork,
            Self::Cancelled => RecoveryAction::None,
        }
    }
}

/// Actionable client recovery hint attached to a `CanonicalError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryAction {
    None,
    Retry,
    EditAndRetry,
    RefreshState,
    SwitchModel,
    ConfigureModel,
    Reauthenticate,
    ReconnectHost,
    CheckNetwork,
    WaitAndRetry,
    CancelActiveTurn,
}

/// Authoritative, serializable error payload (`schema_version = 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanonicalError {
    #[serde(default = "default_schema_version")]
    pub schema_version: u8,
    pub code: String,
    pub category: ErrorCategory,
    pub retryable: bool,
    pub recovery_action: RecoveryAction,
    pub user_message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debug_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, Value>,
}

impl CanonicalError {
    /// Construct a `CanonicalError` with sensible category defaults for `retryable`,
    /// `recovery_action`, and `http_status`.
    pub fn new(
        code: impl Into<String>,
        category: ErrorCategory,
        user_message: impl Into<String>,
    ) -> Self {
        Self {
            schema_version: CANONICAL_ERROR_SCHEMA_VERSION,
            code: code.into(),
            category,
            retryable: category.default_retryable(),
            recovery_action: category.default_recovery_action(),
            user_message: user_message.into(),
            debug_detail: None,
            retry_after_ms: None,
            http_status: Some(category.default_http_status()),
            request_id: None,
            metadata: BTreeMap::new(),
        }
    }

    /// Classify a known machine error code into a `CanonicalError` with exact
    /// `category`, `retryable`, `recovery_action`, and `http_status`.
    pub fn from_code(code: &str, message: impl Into<String>) -> Self {
        let normalized = code.trim().to_ascii_lowercase();
        let (category, retryable, recovery_action, http_status) = match normalized.as_str() {
            "not_found"
            | "resource_not_found"
            | "task_not_found"
            | "conversation_not_found"
            | "session_not_found" => (
                ErrorCategory::NotFound,
                false,
                RecoveryAction::RefreshState,
                404,
            ),
            "unauthorized" | "auth_required" | "invalid_token" | "token_expired" => (
                ErrorCategory::Auth,
                false,
                RecoveryAction::Reauthenticate,
                401,
            ),
            "forbidden" | "csrf_blocked" | "access_denied" | "permission_denied" => (
                ErrorCategory::Auth,
                false,
                RecoveryAction::Reauthenticate,
                403,
            ),
            "conversation_busy" => (
                ErrorCategory::Conflict,
                false,
                RecoveryAction::CancelActiveTurn,
                409,
            ),
            "revision_conflict"
            | "submission_conflict"
            | "task_owner_mismatch"
            | "conflict" => (
                ErrorCategory::Conflict,
                false,
                RecoveryAction::RefreshState,
                409,
            ),
            "rate_limited" | "rate_limit_exceeded" | "quota_exceeded" => (
                ErrorCategory::RateLimit,
                true,
                RecoveryAction::WaitAndRetry,
                429,
            ),
            "upstream_error"
            | "provider_error"
            | "provider_unavailable"
            | "bad_gateway" => (ErrorCategory::Upstream, true, RecoveryAction::Retry, 502),
            "network_timeout" | "timeout" | "gateway_timeout" => (
                ErrorCategory::Network,
                true,
                RecoveryAction::CheckNetwork,
                504,
            ),
            "network_error" | "connection_refused" => (
                ErrorCategory::Network,
                true,
                RecoveryAction::CheckNetwork,
                503,
            ),
            "host_unreachable" | "host_disconnected" => (
                ErrorCategory::Network,
                true,
                RecoveryAction::ReconnectHost,
                503,
            ),
            "cancelled" | "aborted" | "turn_cancelled" => {
                (ErrorCategory::Cancelled, false, RecoveryAction::None, 499)
            }
            "storage_error" | "database_error" | "corrupted_session_state" => {
                (ErrorCategory::Storage, false, RecoveryAction::Retry, 500)
            }
            "invalid_argument"
            | "bad_request"
            | "validation_error"
            | "schema_validation_failed" => (
                ErrorCategory::Validation,
                false,
                RecoveryAction::EditAndRetry,
                400,
            ),
            "context_overflow" | "context_length_exceeded" => (
                ErrorCategory::Validation,
                false,
                RecoveryAction::SwitchModel,
                400,
            ),
            "model_not_configured" | "no_model_configured" => (
                ErrorCategory::Validation,
                false,
                RecoveryAction::ConfigureModel,
                400,
            ),
            "loop_guard_triggered" | "repetitive_reasoning" => (
                ErrorCategory::Upstream,
                false,
                RecoveryAction::EditAndRetry,
                502,
            ),
            _ => (ErrorCategory::Internal, false, RecoveryAction::Retry, 500),
        };

        Self {
            schema_version: CANONICAL_ERROR_SCHEMA_VERSION,
            code: code.to_string(),
            category,
            retryable,
            recovery_action,
            user_message: message.into(),
            debug_detail: None,
            retry_after_ms: None,
            http_status: Some(http_status),
            request_id: None,
            metadata: BTreeMap::new(),
        }
    }

    pub fn with_debug_detail(mut self, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        if !detail.is_empty() {
            self.debug_detail = Some(detail);
        }
        self
    }

    pub fn with_http_status(mut self, status: u16) -> Self {
        self.http_status = Some(status);
        self
    }

    pub fn with_retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn with_recovery_action(mut self, action: RecoveryAction) -> Self {
        self.recovery_action = action;
        self
    }

    pub fn with_retry_after_ms(mut self, retry_after_ms: u64) -> Self {
        self.retry_after_ms = Some(retry_after_ms);
        self
    }

    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        let request_id = request_id.into();
        if !request_id.is_empty() {
            self.request_id = Some(request_id);
        }
        self
    }

    pub fn with_metadata(mut self, key: impl Into<String>, value: Value) -> Self {
        self.metadata.insert(key.into(), value);
        self
    }

    /// Effective HTTP status code: explicit `http_status` if set, otherwise the
    /// default status code for `self.category`.
    pub fn default_http_status(&self) -> u16 {
        self.http_status
            .unwrap_or_else(|| self.category.default_http_status())
    }
}

impl fmt::Display for CanonicalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn from_code_classifies_all_known_machine_codes() {
        let cases: &[(&str, ErrorCategory, bool, RecoveryAction, u16)] = &[
            (
                "not_found",
                ErrorCategory::NotFound,
                false,
                RecoveryAction::RefreshState,
                404,
            ),
            (
                "resource_not_found",
                ErrorCategory::NotFound,
                false,
                RecoveryAction::RefreshState,
                404,
            ),
            (
                "task_not_found",
                ErrorCategory::NotFound,
                false,
                RecoveryAction::RefreshState,
                404,
            ),
            (
                "unauthorized",
                ErrorCategory::Auth,
                false,
                RecoveryAction::Reauthenticate,
                401,
            ),
            (
                "forbidden",
                ErrorCategory::Auth,
                false,
                RecoveryAction::Reauthenticate,
                403,
            ),
            (
                "csrf_blocked",
                ErrorCategory::Auth,
                false,
                RecoveryAction::Reauthenticate,
                403,
            ),
            (
                "conversation_busy",
                ErrorCategory::Conflict,
                false,
                RecoveryAction::CancelActiveTurn,
                409,
            ),
            (
                "revision_conflict",
                ErrorCategory::Conflict,
                false,
                RecoveryAction::RefreshState,
                409,
            ),
            (
                "submission_conflict",
                ErrorCategory::Conflict,
                false,
                RecoveryAction::RefreshState,
                409,
            ),
            (
                "task_owner_mismatch",
                ErrorCategory::Conflict,
                false,
                RecoveryAction::RefreshState,
                409,
            ),
            (
                "rate_limited",
                ErrorCategory::RateLimit,
                true,
                RecoveryAction::WaitAndRetry,
                429,
            ),
            (
                "upstream_error",
                ErrorCategory::Upstream,
                true,
                RecoveryAction::Retry,
                502,
            ),
            (
                "network_timeout",
                ErrorCategory::Network,
                true,
                RecoveryAction::CheckNetwork,
                504,
            ),
            (
                "cancelled",
                ErrorCategory::Cancelled,
                false,
                RecoveryAction::None,
                499,
            ),
            (
                "storage_error",
                ErrorCategory::Storage,
                false,
                RecoveryAction::Retry,
                500,
            ),
            (
                "invalid_argument",
                ErrorCategory::Validation,
                false,
                RecoveryAction::EditAndRetry,
                400,
            ),
            (
                "model_not_configured",
                ErrorCategory::Validation,
                false,
                RecoveryAction::ConfigureModel,
                400,
            ),
            (
                "unknown_code_xyz",
                ErrorCategory::Internal,
                false,
                RecoveryAction::Retry,
                500,
            ),
        ];

        for &(code, category, retryable, recovery_action, status) in cases {
            let err = CanonicalError::from_code(code, "message");
            assert_eq!(err.schema_version, 1, "code={code}");
            assert_eq!(err.code, code, "code={code}");
            assert_eq!(err.category, category, "code={code}");
            assert_eq!(err.retryable, retryable, "code={code}");
            assert_eq!(err.recovery_action, recovery_action, "code={code}");
            assert_eq!(err.default_http_status(), status, "code={code}");
        }
    }

    #[test]
    fn canonical_error_builders_and_serde_roundtrip() {
        let err = CanonicalError::new("rate_limited", ErrorCategory::RateLimit, "Slow down")
            .with_debug_detail("provider 429 body")
            .with_http_status(429)
            .with_retryable(true)
            .with_recovery_action(RecoveryAction::WaitAndRetry)
            .with_retry_after_ms(3_000)
            .with_request_id("req_123")
            .with_metadata("provider", json!("openai"));

        let val = serde_json::to_value(&err).unwrap();
        assert_eq!(val["schema_version"], json!(1));
        assert_eq!(val["code"], json!("rate_limited"));
        assert_eq!(val["category"], json!("rate_limit"));
        assert_eq!(val["recovery_action"], json!("wait_and_retry"));
        assert_eq!(val["retry_after_ms"], json!(3_000));
        assert_eq!(val["request_id"], json!("req_123"));
        assert_eq!(val["metadata"]["provider"], json!("openai"));

        let roundtrip: CanonicalError = serde_json::from_value(val).unwrap();
        assert_eq!(roundtrip, err);

        // Optional fields are omitted when unset.
        let minimal = CanonicalError::new("cancelled", ErrorCategory::Cancelled, "Cancelled.");
        let minimal_val = serde_json::to_value(&minimal).unwrap();
        let obj = minimal_val.as_object().unwrap();
        assert!(!obj.contains_key("debug_detail"));
        assert!(!obj.contains_key("retry_after_ms"));
        assert!(!obj.contains_key("request_id"));
        assert!(!obj.contains_key("metadata"));
    }
}
