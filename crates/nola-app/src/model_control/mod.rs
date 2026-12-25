// SPDX-License-Identifier: Apache-2.0
//! Authoritative, transport-agnostic Core model control plane shared across
//! WebHost HTTP/SSE, Daemon UDS / FFI (macOS, iOS, Android), and CLI/TUI.

pub mod chatgpt_plan;
pub(crate) mod connections;
pub(crate) mod discovery;
pub(crate) mod edit;
pub(crate) mod endpoint;
pub mod local;
pub mod remote;
pub mod routing;
pub(crate) mod probe;
pub(crate) mod profiles;
