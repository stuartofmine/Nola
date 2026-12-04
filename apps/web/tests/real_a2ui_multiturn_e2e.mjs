#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// Real live-host multi-turn paired A2UI end-to-end verification suite.
// Exercises a running Nola Host (`nola server`) with the real configured LLM:
//   1. Paired mobile submission (canonical request_digest) naturally triggering A2UI
//   2. Live `assistant_journal_committed_v1` + `assistant_run_terminal_committed_v1`
//      and canonical journal `ui_surface` part ownership (`authority_id == source_store_epoch`,
//      `message_id == assistant_message_id`)
//   3. Paired `/api/mobile/.../ui-surfaces` envelope & non-mutating Draft Preview
//   4. Stale revision conflict (409 on Web, HTTP 200 paired envelope on Mobile)
//   5. Multi-field edit + Button action commit (`rev 1 -> 2`)
//   6. Turn 2 follow-up carrying `ui_action` creating a distinct second surface (zero duplication)
//   7. Reload hydration (`GET /messages`) reflecting live revision without 409 loops.
//
// Usage:
//   NOLA_TEST_HOST=http://127.0.0.1:5001 node apps/web/tests/real_a2ui_multiturn_e2e.mjs

import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const BASE = (process.env.NOLA_TEST_HOST || "http://127.0.0.1:5001").replace(/\/+$/, "");

function resolveMobileToken() {
  if (process.env.NOLA_TEST_TOKEN) return process.env.NOLA_TEST_TOKEN.trim();
  const nolaHome = process.env.NOLA_HOME || path.join(os.homedir(), ".nola");
  const tokenPath = path.join(nolaHome, "web", "mobile-access-token");
  if (fs.existsSync(tokenPath)) {
    return fs.readFileSync(tokenPath, "utf8").trim();
  }
  throw new Error(`Missing NOLA_TEST_TOKEN and ${tokenPath} not found`);
}

const TOKEN = resolveMobileToken();

function canonicalJson(val) {
  if (val === null || typeof val !== "object") return JSON.stringify(val);
  if (Array.isArray(val)) return "[" + val.map(canonicalJson).join(",") + "]";
  const keys = Object.keys(val).sort();
  return "{" + keys.map((k) => JSON.stringify(k) + ":" + canonicalJson(val[k])).join(",") + "}";
}

function sha256Hex(str) {
  return crypto.createHash("sha256").update(str, "utf8").digest("hex");
}

function headers(extra = {}) {
  return {
    Authorization: `Bearer ${TOKEN}`,
    "Content-Type": "application/json",
    Origin: BASE,
    ...extra,
  };
}

async function api(method, apiPath, body) {
  const res = await fetch(`${BASE}${apiPath}`, {
    method,
    headers: headers(),
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });
  const text = await res.text();
  let json = null;
  try {
    json = JSON.parse(text);
  } catch {}
  return { status: res.status, json, text };
}

async function sendSSE(apiPath, body) {
  const res = await fetch(`${BASE}${apiPath}`, {
    method: "POST",
    headers: headers({ Accept: "text/event-stream" }),
    body: JSON.stringify(body),
  });
  if (!res.ok) {
    throw new Error(`SSE ${apiPath} HTTP ${res.status}: ${await res.text()}`);
  }
  const reader = res.body.getReader();
  const dec = new TextDecoder();
  let buf = "";
  let text = "";
  const tools = [];
  const surfaces = [];
  const journalHints = [];
  const terminalHints = [];
  let error = null;

  while (true) {
    const { done, value } = await reader.read();
    if (done) break;
    buf += dec.decode(value, { stream: true });
    let idx;
    while ((idx = buf.indexOf("\n\n")) >= 0) {
      const chunk = buf.slice(0, idx).trim();
      buf = buf.slice(idx + 2);
      if (!chunk.startsWith("data:")) continue;
      const payload = chunk.slice(5).trim();
      if (payload === "[DONE]") continue;
      try {
        const ev = JSON.parse(payload);
        if (ev.type === "text_delta" && ev.delta) text += ev.delta;
        if (ev.type === "tool_started") tools.push({ name: ev.name, call_id: ev.call_id });
        if (ev.type === "tool_finished") {
          const t = tools.find((x) => x.call_id === ev.call_id);
          if (t) {
            t.is_error = ev.is_error;
            t.summary = ev.summary;
          }
        }
        if (ev.type === "ui_surface" && ev.snapshot) surfaces.push(ev.snapshot);
        if (ev.type === "assistant_journal_committed_v1") journalHints.push(ev);
        if (ev.type === "assistant_run_terminal_committed_v1") terminalHints.push(ev);
        if (ev.type === "error") error = ev;
      } catch {}
    }
  }
  return { text, tools, surfaces, journalHints, terminalHints, error };
}

function assert(cond, msg) {
  if (!cond) throw new Error(`ASSERTION FAILED: ${msg}`);
}

const createdConvs = [];
async function createConv(title) {
  const r = await api("POST", "/api/chat/conversations", { title });
  assert(r.status === 200 || r.status === 201, `createConv failed: ${r.status} ${r.text}`);
  const id = r.json.id || r.json.conversation?.id;
  createdConvs.push(id);
  return id;
}

async function cleanup() {
  for (const id of createdConvs) {
    await api("DELETE", `/api/chat/conversations/${id}`).catch(() => {});
  }
}

try {
  const health = await api("GET", "/api/health");
  const hostId = health.json?.host?.id;
  assert(hostId, "Host health is missing its identity");
  const convId = await createConv("Real A2UI Paired Multi-Turn E2E");
  const initial = await api("GET", `/api/mobile/chat/conversations/${convId}/ui-surfaces`);
  const epoch = initial.json?.source_store_epoch;
  assert(epoch && initial.json?.source_host_id === hostId, "Surface authority mismatch");
  const clientId = "e2e-paired-a2ui";
  const sub1 = `sub-a2ui-1-${Date.now()}`;
  const userMsg1 = `u-a2ui-1-${Date.now()}`;
  const asstMsg1 = `a-a2ui-1-${Date.now()}`;
  const prompt1 =
    "帮我策划一场10人团队的周末团建活动，先让我通过表单选择目的地类型、每人预算滑块、出发日期、是否需要住宿，并有一个生成行前准备与分工清单的按钮。提交后根据选择生成一张新的交互清单。";

  const frozen1 = {
    expected_host_id: hostId,
    conversationId: convId,
    client_id: clientId,
    submission_id: sub1,
    user_message_id: userMsg1,
    assistant_message_id: asstMsg1,
    content: prompt1,
  };
  const submitBody1 = { ...frozen1, request_digest: sha256Hex(canonicalJson(frozen1)) };

  const turn1 = await sendSSE(`/api/mobile/chat/conversations/${convId}/messages`, submitBody1);
  assert(!turn1.error, `Turn 1 SSE error: ${JSON.stringify(turn1.error)}`);
  assert(
    turn1.tools.some((t) => t.name === "render_ui_surface" && !t.is_error),
    "Turn 1 must naturally invoke render_ui_surface"
  );
  assert(turn1.journalHints.length >= 2, "Turn 1 must stream live journal hints");
  assert(turn1.terminalHints.length === 1, "Turn 1 must emit terminal seal hint");

  const headsRes = await api("POST", `/api/mobile/chat/conversations/${convId}/messages`, {
    expected_host_id: hostId,
    operation: "heads",
    conversation_id: convId,
    run_id: sub1,
    limit: 16,
  });
  const head = headsRes.json?.result?.[0];
  assert(head, `Expected journal head: ${headsRes.text}`);

  const partsRes = await api("POST", `/api/mobile/chat/conversations/${convId}/messages`, {
    expected_host_id: hostId,
    operation: "parts",
    through: head,
    limit: 32,
  });
  const parts = partsRes.json?.result?.parts || [];
  const uiPart = parts.find((p) => p.metadata?.kind === "ui_surface");
  assert(uiPart, "Canonical journal missing 'ui_surface' part");
  const uiRef = uiPart.metadata?.data?.surface;
  assert(uiRef?.identity?.owner?.authority_id === epoch, "Journal ui_surface authority_id != epoch");
  assert(uiRef?.identity?.owner?.message_id === asstMsg1, "Journal ui_surface message_id mismatch");

  const pairedList = await api("GET", `/api/mobile/chat/conversations/${convId}/ui-surfaces`);
  assert(pairedList.json?.source_store_epoch === epoch, "Paired /ui-surfaces missing epoch");
  const pairedSurfaces = Array.isArray(pairedList.json.result)
    ? pairedList.json.result
    : pairedList.json.result?.surfaces || [];
  const surf1 = pairedSurfaces[0];
  assert(surf1, "Paired /ui-surfaces returned empty");

  const nodes1 = Object.values(surf1.nodes || {});
  const editableNodes = nodes1.filter(
    (n) =>
      n.bindings &&
      Object.keys(n.bindings).length > 0 &&
      !n.props?.disabled &&
      ["TextField", "Slider", "ChoicePicker", "CheckBox", "DateTimeInput"].includes(n.component)
  );
  assert(editableNodes.length >= 2, "Expected >=2 interactive controls");
  const edits = editableNodes.slice(0, 3).map((n) => {
    const binding = Object.keys(n.bindings)[0];
    let value = "山野露营";
    if (n.component === "Slider") {
      value = Math.round((Number(n.props?.min ?? 0) + Number(n.props?.max ?? 100)) / 2);
    } else if (n.component === "CheckBox") {
      value = true;
    } else if (n.component === "DateTimeInput") {
      value = "2026-12-12";
    } else if (n.component === "ChoicePicker" && Array.isArray(n.props?.options) && n.props.options.length > 0) {
      const o = n.props.options[0];
      value = typeof o === "string" ? o : (o.value ?? o.label ?? "opt");
    }
    return { type: "set", instance_id: n.instance_id, binding, value };
  });

  const prevRes = await api("POST", `/api/mobile/chat/conversations/${convId}/ui-surface-preview`, {
    expected_host_id: hostId,
    identity: surf1.identity,
    expected_surface_revision: surf1.revision,
    edits,
    draft_generation: 1,
  });
  assert(prevRes.status === 200 && prevRes.json?.source_store_epoch === epoch, "Draft preview failed");

  const webConflict = await api("POST", `/api/chat/conversations/${convId}/ui-interactions`, {
    identity: surf1.identity,
    expected_surface_revision: 99,
    edits,
    action: null,
  });
  assert(webConflict.status === 409, `Expected 409 on web conflict, got ${webConflict.status}`);

  const pairedConflict = await api("POST", `/api/mobile/chat/conversations/${convId}/ui-interactions`, {
    expected_host_id: hostId,
    identity: surf1.identity,
    expected_surface_revision: 99,
    edits,
    action: null,
  });
  assert(
    pairedConflict.status === 200 && pairedConflict.json?.result?.status === "conflict",
    `Paired conflict failed: ${pairedConflict.text}`
  );

  const extractActions = (n) => (Array.isArray(n.actions) ? n.actions : Object.values(n.actions || {}));
  const btnNode = nodes1.find((n) => extractActions(n).length > 0 && !n.props?.disabled);
  const firstAct = btnNode ? extractActions(btnNode)[0] : null;
  const actId = typeof firstAct === "string" ? firstAct : firstAct?.action_id || firstAct?.id;
  assert(btnNode && actId, "Expected enabled action button");

  const commitRes = await api("POST", `/api/mobile/chat/conversations/${convId}/ui-interactions`, {
    expected_host_id: hostId,
    client_id: clientId,
    submission_id: crypto.randomUUID(),
    identity: surf1.identity,
    expected_surface_revision: surf1.revision,
    edits,
    action: { instance_id: btnNode.instance_id, action_id: actId },
  });
  const committed = commitRes.json?.result;
  assert(committed?.status === "committed" && committed.snapshot.revision === surf1.revision + 1, "Commit failed");

  const state = await api("POST", `/api/mobile/chat/conversations/${convId}/events`, {
    expected_host_id: hostId, expected_source_store_epoch: epoch, client_id: clientId,
  });
  const queued = state.json?.result?.head;
  assert(queued?.command_id === committed.receipt.queued_submission_id, "Committed action is missing from queue");
  assert(queued.submission_text === committed.uiAction.summary, "Action text changed during handoff");
  const frozen2 = {
    expected_host_id: hostId, conversationId: convId, client_id: clientId,
    submission_id: queued.command_id, queued_user_command_id: queued.command_id,
    user_message_id: queued.user_message_id, assistant_message_id: queued.command_id + ":assistant",
    content: "表单操作", // Older clients sent a placeholder. Core owns the actual text.
  };
  const turn2 = await sendSSE(`/api/mobile/chat/conversations/${convId}/messages`,
    { ...frozen2, request_digest: sha256Hex(canonicalJson(frozen2)) });
  assert(!turn2.error, "Queued turn failed: " + JSON.stringify(turn2.error));
  assert(turn2.surfaces.length === 1 && turn2.surfaces[0].identity.surface_id !== surf1.identity.surface_id, "Turn 2 surface isolation failed");

  const msgReload = await api("GET", `/api/chat/conversations/${convId}/messages`);
  assert(msgReload.json?.messages?.some(m => m.role === "user" && m.content === queued.submission_text),
    "Reloaded transcript lost the actual choices from the queued form");
  const asstMsgs = (msgReload.json?.messages || []).filter((m) => m.role === "assistant");
  const m1Surf = asstMsgs[0]?.uiSurfaces?.find((s) => s.identity.surface_id === surf1.identity.surface_id);
  assert(m1Surf?.revision === committed.snapshot.revision, "Reload hydration stale");

  console.log("PASS: Real multi-turn paired A2UI E2E passed.");
} finally {
  await cleanup();
}
