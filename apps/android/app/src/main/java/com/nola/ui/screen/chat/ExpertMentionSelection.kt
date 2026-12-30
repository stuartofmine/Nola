package com.nola.ui.screen.chat

import com.nola.data.repository.AgentDirectory
import com.nola.data.repository.PersistentAgent
import com.nola.data.repository.AgentRoomSnapshot

internal class ExpertSelectionChanged : IllegalStateException()
internal fun currentExpertParticipant(room: AgentRoomSnapshot, agent: PersistentAgent): com.nola.data.repository.RoomParticipant? {
    val member = room.room.participants.singleOrNull { it.agentId == agent.id && it.active }
    if (member != null && member.agentRevision != agent.revision) throw ExpertSelectionChanged()
    return member
}

internal fun rejoinedExpertParticipant(previous: AgentRoomSnapshot, next: AgentRoomSnapshot, agent: PersistentAgent): com.nola.data.repository.RoomParticipant {
    if (next.room.id != previous.room.id || next.revision <= previous.revision) throw ExpertSelectionChanged()
    val old = previous.room.participants.singleOrNull { it.agentId == agent.id && it.active } ?: throw ExpertSelectionChanged()
    val member = currentExpertParticipant(next, agent) ?: throw ExpertSelectionChanged()
    val retained = next.room.participants.singleOrNull { it.id == old.id }
    if ((retained != null && (retained.active || retained.contextConversationId != old.contextConversationId || retained.agentRevision != old.agentRevision)) ||
        member.id == old.id || member.contextConversationId == old.contextConversationId || previous.room.participants.any { it.id == member.id }) {
        throw ExpertSelectionChanged()
    }
    return member
}
