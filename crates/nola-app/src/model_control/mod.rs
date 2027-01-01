// SPDX-License-Identifier: AGPL-3.0-only
//! Authoritative, transport-agnostic Core model control plane shared across
//! WebHost HTTP/SSE, Daemon UDS / FFI (macOS, iOS, Android), and CLI/TUI.

pub(crate) mod availability;
pub mod chatgpt_plan;
pub(crate) mod chatgpt_sign_in;
pub(crate) mod connections;
pub(crate) mod discovery;
pub(crate) mod edit;
pub(crate) mod endpoint;
pub mod local;
pub mod remote;
pub mod routing;
pub(crate) mod probe;
pub(crate) mod profiles;
