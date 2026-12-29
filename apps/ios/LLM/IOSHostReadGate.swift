// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// Shared across iOS and macOS via `AppleHostReadGate` so `WebAgentProvider`,
/// `AppleConversationQueue`, `ChatConversationsSheet`, and `IOSRemoteBotAPI`
/// share a single 30-second offline circuit breaker per origin.
typealias IOSHostReadGate = AppleHostReadGate
