// SPDX-License-Identifier: AGPL-3.0-only
// Transport values only. Core owns record validation, content roots and recovery.
import Foundation

typealias IOSAssistantJournalIdentity = AppleAssistantJournalIdentity

typealias IOSAssistantJournalCursor = AppleAssistantJournalCursor

typealias IOSAssistantJournalNotification = AppleAssistantJournalNotification

// This is source completion evidence, not a local completion flag. Application
// must admit its immutable manifest after all required journal heads are durable.
typealias IOSRunMessageAdmissionCursor = AppleRunMessageAdmissionCursor

typealias IOSRunMessageAdmissionPage = AppleRunMessageAdmissionPage<AgentCoreJSONValue>

// Transport retains the complete result evidence. Rust validates source ownership,
// required variant fields and digest before accepting any terminal publication.
public typealias IOSRunResult = AppleRunResult<AgentCoreJSONValue>

typealias IOSAssistantRunTerminalSeal = AppleAssistantRunTerminalSeal<AgentCoreJSONValue>

typealias IOSAssistantRunTerminalRead = AppleAssistantRunTerminalRead<AgentCoreJSONValue, IOSCommittedRunContextUsage>

typealias IOSAssistantRunTerminalManifestEntry = AppleAssistantRunTerminalManifestEntry

typealias IOSAssistantRunTerminalManifestPage = AppleAssistantRunTerminalManifestPage<AgentCoreJSONValue>

typealias IOSAssistantRunTerminalReception = AppleAssistantRunTerminalReception<AgentCoreJSONValue>

typealias IOSAssistantJournalRecord = AppleAssistantJournalRecord<AgentCoreJSONValue>

typealias IOSAssistantJournalContentReference = AppleAssistantJournalContentReference

typealias IOSAssistantJournalContentNeed = AppleAssistantJournalContentNeed

typealias IOSAssistantJournalChunk = AppleAssistantJournalChunk

typealias IOSAssistantJournalSnapshot = AppleAssistantJournalSnapshot

typealias IOSAssistantJournalReceipt = AppleAssistantJournalReceipt

typealias IOSAssistantJournalReceptionState = AppleAssistantJournalReceptionState

typealias IOSAssistantJournalCatchUpError = AppleAssistantJournalCatchUpError

typealias IOSAssistantJournalPage = AppleAssistantJournalPage<AgentCoreJSONValue>

typealias IOSAssistantJournalReadRequest = AppleAssistantJournalReadRequest<AgentCoreJSONValue>

// JSON adapters retain each platform transport; protocol validation is shared.
