// SPDX-License-Identifier: AGPL-3.0-only
//! The coordinator chooses a role and an optional target. Core resolves Bot
//! identities, then the ordinary worker lease is the sole execution record.
use super::*;
use nola_engine::verify_gate::{AssignmentKind, WorkerAssignment};
use nola_modules::bots::BotRecord;

type Error = (&'static str, String);
const MAX_SHARED: usize = 16;
const DUTY_PREVIEW: usize = 160;
const MAX_SHARED_BYTES: usize = 12 * 1024;
const PROTOCOL: u64 = 1;

fn invalid(message: &str) -> Error {
    ("invalid_params", message.to_owned())
}

fn denied(message: &str) -> Error {
    ("spawn_gate_rejected", message.to_owned())
}

fn label(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && text == text.trim() && !text.contains(char::is_control)
}

/// The only Bot fields allowed to leave a catalog. In particular, no paths,
/// credentials, documents, tool grants or conversation history travel here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    pub id: String,
    pub name: String,
    pub duty: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl Profile {
    fn valid(&self) -> bool {
        label(&self.id, 128)
            && label(&self.name, 192)
            && self.duty.len() <= 4096
            && !self.duty.contains('\0')
            && self.model.as_ref().is_none_or(|s| label(s, 256))
            && self.effort.as_ref().is_none_or(|s| label(s, 32))
    }

    fn available(bot: &BotRecord, id: &str, mobile: bool) -> bool {
        bot.id == id
            && bot.enabled
            && (!mobile || bot.mobile_accessible)
            && bot
                .execution_backend
                .as_deref()
                .is_none_or(|backend| matches!(backend.trim(), "" | "nola" | "nola-v2"))
    }

    fn load(view: &StoreSnapshot<'_>, id: &str, mobile: bool) -> Result<Option<Self>, StoreError> {
        Ok(view
            .bot_without_avatar(id)?
            .and_then(|bot| Self::from_bot(bot, id, mobile)))
    }

    fn from_bot(bot: BotRecord, id: &str, mobile: bool) -> Option<Self> {
        if !Self::available(&bot, id, mobile) {
            return None;
        }
        let trimmed = |x: String| x.trim().to_string();
        let result = Self {
            id: bot.id,
            name: trimmed(bot.name),
            duty: trimmed(bot.description),
            revision: Some(bot.updated_at_ms),
            model: bot.model_override.map(trimmed).filter(|x| !x.is_empty()),
            effort: bot.reasoning_effort.map(trimmed).filter(|x| !x.is_empty()),
        };
        result.valid().then_some(result)
    }

    // Only this projection crosses the device boundary in a heartbeat.
    // Even edits outside the preview invalidate outstanding publications.
    fn publication(&self) -> Self {
        Self {
            id: self.id.clone(),
            name: self.name.clone(),
            revision: self.revision,
            duty: self.duty.chars().take(DUTY_PREVIEW).collect(),
            model: None,
            effort: None,
        }
    }

    fn resolve_local(&self, view: &StoreSnapshot<'_>) -> Result<Option<Self>, StoreError> {
        Ok(Self::load(view, &self.id, false)?.filter(|profile| &profile.publication() == self))
    }

    fn is_publication(&self) -> bool {
        self.valid()
            && self.revision.is_some()
            && self.model.is_none()
            && self.effort.is_none()
            && self.duty.chars().count() <= DUTY_PREVIEW
    }

    fn listing(&self, device: Option<&str>) -> Value {
        let identity = WorkerAssignment {
            kind: if device.is_some() {
                AssignmentKind::NodeBot
            } else {
                AssignmentKind::Bot
            },
            bot_id: Some(self.id.clone()),
            target_node_id: device.map(str::to_owned),
            name: None,
        };
        json!({
            "bot_id": self.id, "name": self.name, "assignment": identity,
            "duty": self.duty.chars().take(DUTY_PREVIEW).collect::<String>()
        })
    }
}

/// A worker opts in during heartbeat and again when claiming an assignment.
/// Older v2 workers can still claim jobs without an assignment.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Directory {
    protocol: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) heartbeat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    bots: Vec<Profile>,
}

impl Directory {
    pub(super) fn is_empty(&self) -> bool {
        self.protocol == 0
    }

    pub(super) fn heartbeat(body: &Value) -> Result<Self, Error> {
        if body["assignment_protocol"] != PROTOCOL {
            return Ok(Self::default());
        }
        let empty = Self {
            protocol: PROTOCOL,
            heartbeat_id: Some(new_id()),
            bots: Vec::new(),
        };
        let Some(shared) = body.get("shared_bots") else {
            return Ok(empty);
        };
        let count = shared
            .as_array()
            .ok_or_else(|| invalid("Invalid shared Bot catalog"))?
            .len();
        if count == 0 {
            return Ok(empty);
        }
        // Enforce the same compact JSON limit as the CLI before copying any
        // worker-supplied strings. The bounded writer counts escaping too.
        if count > MAX_SHARED
            || serde_json::to_writer(&mut [0u8; MAX_SHARED_BYTES][..], shared).is_err()
        {
            return Err(invalid(
                "Shared Bot catalog must contain at most 16 profiles and 12 KiB",
            ));
        }
        let bots = Vec::<Profile>::deserialize(shared)
            .map_err(|_| invalid("Invalid shared Bot catalog"))?;
        let mut ids = BTreeSet::new();
        if body["model_source"] != "worker"
            || body["task_scope"] == "commands"
            || !bots.iter().all(|b| b.is_publication() && ids.insert(&b.id))
        {
            return Err(invalid(
                "Shared Bots require a worker model and unique bounded profiles",
            ));
        }
        Ok(Self { bots, ..empty })
    }
}

/// Persist the resolved task role with the job. The client projection contains
/// only identity. The runner receives the frozen duty, never a live Bot store.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assignment {
    #[serde(flatten)]
    pub identity: WorkerAssignment,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) profile: Option<Profile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    registration: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    mobile: bool,
    // An eligibility hint for a saved Bot's explicit model. Never a grant.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    default_connection: bool,
}

impl Assignment {
    pub(super) fn pinned_to(&self, node_id: &str, registration: &str) -> bool {
        self.identity.target_node_id.as_deref() == Some(node_id)
            && self.registration.as_deref() == Some(registration)
    }

    fn matches(&self, worker: &RegisteredNode, source: Option<&str>) -> bool {
        if worker.directory.protocol != PROTOCOL
            || self
                .identity
                .target_node_id
                .as_ref()
                .is_some_and(|n| n != &worker.node.node_id)
            || self
                .registration
                .as_ref()
                .is_some_and(|r| Some(r) != registration(worker).as_ref())
        {
            return false;
        }
        match self.identity.kind {
            AssignmentKind::NodeBot => {
                source == Some("worker")
                    && self
                        .profile
                        .as_ref()
                        .is_some_and(|p| worker.directory.bots.contains(p))
            }
            // Device credentials cannot resolve a model bound by the host.
            AssignmentKind::Bot if self.profile.as_ref().is_some_and(|p| p.model.is_some()) => {
                source == Some("host") || (source == Some("delegated") && self.default_connection)
            }
            _ => true,
        }
    }

    /// A withdrawal is final only on a real pull from the pinned registration.
    /// A startup protocol probe can temporarily publish an empty directory.
    /// The write transaction rechecks eligibility before granting any lease.
    pub(super) fn can_resolve(&self, worker: &RegisteredNode, source: Option<&str>) -> bool {
        self.matches(worker, source)
            || (self.identity.kind == AssignmentKind::NodeBot
                && registration(worker).is_some_and(|id| self.pinned_to(&worker.node.node_id, &id)))
    }

    fn eligible_node(&self, worker: &RegisteredNode, os: &str, model: bool, now: i64) -> bool {
        let node = &worker.node;
        let source = node.model_source.as_deref();
        node.is_online(now)
            && node.task_scope.allows(model)
            && (!model || matches!(source, Some("host" | "worker" | "delegated")))
            && node.supports_os(os)
            && self.matches(worker, source)
    }

    // A deployment can use a custom capability on every eligible machine.
    // Resolve that one route without pinning a particular machine. If more
    // than one capability is available, leave the normal default in place.
    fn unique_capability<'a>(
        &self,
        nodes: &'a [RegisteredNode],
        spec: &SubtaskDispatchSpec,
    ) -> Option<&'a str> {
        let now = now_ms();
        let model = spec.mode.uses_model(spec.command.as_deref(), &spec.goal);
        let mut caps = nodes
            .iter()
            .filter(|r| self.eligible_node(r, &spec.target_os, model, now))
            .flat_map(|r| &r.node.capabilities);
        let first = caps.next()?;
        (first != "*" && caps.all(|c| c.eq_ignore_ascii_case(first))).then_some(first)
    }

    pub(super) fn current(
        &self,
        view: &StoreSnapshot<'_>,
        job: &VerifyJobRecord,
        now: i64,
    ) -> Result<bool, StoreError> {
        if let Some(id) = &self.identity.target_node_id {
            let node = view.get_module_record::<RegisteredNode>(KIND_VERIFY_NODE, id)?;
            if !node.is_some_and(|worker| {
                self.eligible_node(&worker, &job.target_os, job.uses_model(), now)
                    && worker.node.supports_cap(&job.target_cap)
            }) {
                return Ok(false);
            }
        }
        if self.identity.kind != AssignmentKind::Bot {
            return Ok(true);
        }
        let Some(profile) = self.profile.as_ref() else {
            return Ok(false);
        };
        Ok(self.identity.bot_id.as_deref() == Some(profile.id.as_str())
            && Profile::load(view, &profile.id, self.mobile)?.as_ref() == Some(profile))
    }

    pub(super) fn for_display(&mut self) {
        self.profile = None;
        self.registration = None;
        self.mobile = false;
        self.default_connection = false;
    }
}

fn registration(worker: &RegisteredNode) -> Option<String> {
    worker
        .registered_token_id
        .as_deref()
        .map(|id| sha256_hex(id.as_bytes()))
}

fn active_nodes(store: &Store) -> Result<Vec<RegisteredNode>, Error> {
    let mut nodes = store
        .list_module_records::<RegisteredNode>(KIND_VERIFY_NODE)
        .map_err(storage_error)?;
    let now = now_ms();
    nodes.retain(|n| n.node.is_online(now));
    nodes.sort_by(|a, b| a.node.node_id.cmp(&b.node.node_id));
    Ok(nodes)
}

pub(super) struct Coordinator {
    pub store: Store,
    pub mobile: bool,
}

impl Coordinator {
    pub(super) fn parent(&self, id: &str) -> Result<Option<String>, Error> {
        if id.trim().is_empty() || id.starts_with("sub_") {
            return Err(denied("Only a main conversation can coordinate workers"));
        }
        self.store
            .with_read_snapshot(|view| {
                let session = crate::runtime_state::session_in_snapshot(view, id)?;
                let owner = session.as_ref().map_or(id, |s| s.id.as_str());
                // Child IDs may also be mobile-generated or supplied by another
                // trusted transport. Check persisted ownership, not just the prefix.
                if nola_store::conversation_access::owner_chain(&|k| view.get_kv(k), owner)?.len()
                    != 1
                {
                    return Ok(Err(denied("A child task cannot delegate again")));
                }
                let binding = crate::bot_conversation::binding_id(&|k| view.get_kv(k), owner)?;
                if let Some(ref bot) = binding {
                    if !view
                        .bot_without_avatar::<BotRecord>(bot)?
                        .is_some_and(|b| Profile::available(&b, bot, self.mobile))
                    {
                        return Ok(Err(denied("The main Bot is unavailable")));
                    }
                }
                Ok(Ok(binding))
            })
            .map_err(storage_error)?
    }

    pub(super) fn nodes(&self, owner: &str, parent: Option<&str>) -> Result<Value, Error> {
        const MAX_ROWS: usize = 64;
        let mut nodes = active_nodes(&self.store)?;
        // Give each device one route before considering its other capabilities.
        // Advertise shared profiles only alongside a usable worker entry.
        nodes.sort_by_key(|n| {
            (
                n.directory.bots.is_empty(),
                n.directory.protocol != PROTOCOL,
            )
        });
        let mut routes = Vec::new();
        let mut truncated = false;
        'passes: for primary in [true, false] {
            for node in &nodes {
                let worker = &node.node;
                if !label(&worker.node_id, 192) {
                    truncated = true;
                    continue;
                }
                let caps = worker
                    .capabilities
                    .iter()
                    .filter(|cap| worker.os.len() + 1 + cap.len() <= 128);
                for (i, cap) in caps.enumerate() {
                    if (i == 0) != primary {
                        continue;
                    }
                    if routes.len() == MAX_ROWS {
                        truncated = true;
                        break 'passes;
                    }
                    routes.push((node, cap, primary));
                    if primary {
                        break;
                    }
                }
            }
        }

        let mut saved = Vec::new();
        if owner != "external_mcp_bridge" {
            self.store
                .with_read_snapshot(|view| {
                    view.visit_bots_without_avatars(|id, bot| {
                        if parent == Some(id) {
                            return true;
                        }
                        let Some(profile) = Profile::from_bot(bot, id, self.mobile) else {
                            return true;
                        };
                        if saved.len() == MAX_ROWS {
                            truncated = true;
                            return false;
                        }
                        let mut entry = profile.listing(None);
                        if profile.model.is_some() {
                            entry["needs_host_route"] = json!(true);
                        }
                        saved.push(entry);
                        true
                    })
                })
                .map_err(storage_error)?;
        }

        // Round-robin over categories. Charge each route and its deduplicated
        // capability together. Leave ample room for the envelope below 20 KiB.
        let mut left = 19_000usize;
        let mut push = |out: &mut Vec<Value>, item: Value, extra: usize| {
            let size = item.to_string().len() + 1 + extra;
            if size > left {
                truncated = true;
                return false;
            }
            left -= size;
            out.push(item);
            true
        };
        let mut capabilities = BTreeSet::new();
        let mut workers = Vec::new();
        let mut bots = Vec::new();
        let mut node_bots = Vec::new();
        let mut published = std::collections::VecDeque::new();
        let mut routes = routes.into_iter();
        let mut saved = saved.into_iter();
        for _ in 0..MAX_ROWS {
            if let Some((node, capability, primary)) = routes.next() {
                let worker = &node.node;
                let target = format!("{}:{}", worker.os, capability);
                let entry = json!({
                    "node_id": worker.node_id, "target":target, "tasks":worker.task_scope,
                    "target_os":worker.os, "target_cap":capability,
                    "source":worker.model_source, "assignment_protocol":node.directory.protocol,
                    "free_slots":worker.max_slots.saturating_sub(worker.busy_slots),
                });
                let extra = if capabilities.contains(&target) {
                    0
                } else {
                    json!(target).to_string().len() + 1
                };
                if push(&mut workers, entry, extra) {
                    capabilities.insert(target);
                    if primary {
                        published
                            .extend(node.directory.bots.iter().map(|bot| (&worker.node_id, bot)));
                    }
                }
            }
            if let Some((node_id, bot)) = published.pop_front() {
                let mut entry = bot.listing(Some(node_id));
                entry["target_node_id"] = json!(node_id);
                push(&mut node_bots, entry, 0);
            }
            if let Some(entry) = saved.next() {
                push(&mut bots, entry, 0);
            }
            if routes.len() == 0 && saved.len() == 0 && published.is_empty() {
                break;
            }
        }
        Ok(json!({
            "workers": workers, "bots": bots, "node_bots": node_bots,
            "dispatch": "Duties are previews. To use an existing Bot's duty, copy its assignment exactly and ask it directly in goal. Use role only for a new temporary role. Send one checks array. Add assignment.target_node_id to pin a device. Omit command, OS, capability and timeouts unless needed.",
            "capabilities": capabilities, "truncated": truncated || !published.is_empty(),
        }))
    }

    pub(super) fn plan(
        &self,
        owner: &str,
        parent: Option<&str>,
        checks: &[Value],
        specs: &mut [SubtaskDispatchSpec],
    ) -> Result<Batch, Error> {
        let mut batch = Batch::coordinated();
        if !checks.iter().any(|c| c.get("assignment").is_some()) {
            return Ok(batch);
        }
        let nodes = active_nodes(&self.store)?;
        let mut routing = None;
        for (i, (check, spec)) in checks.iter().zip(specs).enumerate() {
            let Some(raw) = check.get("assignment") else {
                continue;
            };
            let error = |msg: &str| invalid(&format!("checks[{i}].assignment: {msg}"));
            if raw.as_object().is_none_or(|o| {
                o.iter().any(|(k, value)| {
                    !value.is_string()
                        || !matches!(k.as_str(), "kind" | "name" | "bot_id" | "target_node_id")
                })
            }) {
                return Err(error("Expected kind, name, bot_id or target_node_id"));
            }
            let mut identity: WorkerAssignment = serde_json::from_value(raw.clone())
                .map_err(|_| error("Invalid assignment. Use bot, node_bot, role or node."))?;
            if identity
                .target_node_id
                .as_ref()
                .is_some_and(|s| !label(s, 192))
            {
                return Err(error("Invalid target_node_id"));
            }
            let pin = identity
                .target_node_id
                .as_ref()
                .map(|id| {
                    nodes.iter().find(|n| n.node.node_id == *id).ok_or_else(|| {
                        denied("The selected device is offline. Do not substitute another device.")
                    })
                })
                .transpose()?;
            if let Some(device) = pin {
                if check.get("target_os").is_none() {
                    spec.target_os.clone_from(&device.node.os);
                }
            }
            if identity.kind != AssignmentKind::Node
                && !spec.mode.uses_model(spec.command.as_deref(), &spec.goal)
            {
                return Err(error(
                    "A Bot or role requires a goal. Use kind node for commands.",
                ));
            }
            let profile = match identity.kind {
                AssignmentKind::Role => {
                    if identity.bot_id.is_some()
                        || identity.name.as_ref().is_none_or(|v| !label(v, 192))
                    {
                        return Err(error("A temporary role requires only a short name and optional target_node_id."));
                    }
                    None
                }
                AssignmentKind::Node => {
                    if pin.is_none() || identity.bot_id.is_some() || identity.name.is_some() {
                        return Err(error("Node selection requires only target_node_id."));
                    }
                    None
                }
                AssignmentKind::Bot | AssignmentKind::NodeBot => {
                    let id = identity
                        .bot_id
                        .as_deref()
                        .filter(|s| label(s, 128))
                        .ok_or_else(|| error("Choose a bot_id returned by nodes."))?;
                    if identity.name.is_some() {
                        return Err(error(
                            "Bot names come from the catalog. Supply only bot_id.",
                        ));
                    }
                    let profile = if identity.kind == AssignmentKind::NodeBot {
                        pin.ok_or_else(|| error("A device Bot requires target_node_id."))?
                            .directory
                            .bots
                            .iter()
                            .find(|p| p.id == id)
                            .cloned()
                    } else {
                        if parent == Some(id) || owner == "external_mcp_bridge" {
                            return Err(denied(
                                "Only a main conversation can assign a different saved Bot.",
                            ));
                        }
                        self.store
                            .with_read_snapshot(|view| Profile::load(view, id, self.mobile))
                            .map_err(storage_error)?
                    }
                    .ok_or_else(|| {
                        let hint = if identity.kind == AssignmentKind::Bot
                            && nodes.iter().any(|n| n.directory.bots.iter().any(|bot| bot.id == id))
                        {
                            "This ID is in node_bots. Copy its complete assignment including kind node_bot and target_node_id."
                        } else {
                            "Bot unavailable. Call nodes and copy an eligible assignment exactly."
                        };
                        denied(&format!("checks[{i}].assignment: {hint}"))
                    })?;
                    identity.name = Some(profile.name.clone());
                    Some(profile)
                }
            };
            let default_connection = profile
                .as_ref()
                .and_then(|p| p.model.as_deref())
                .is_some_and(|mid| {
                    let cfg = routing
                        .get_or_insert_with(|| crate::config::load_active_config(&self.store));
                    model::assigned_model(&self.store, cfg, mid, true).is_ok()
                });
            let assignment = Assignment {
                identity,
                profile,
                registration: pin.and_then(registration),
                mobile: self.mobile,
                default_connection,
            };
            if pin.is_some() && assignment.registration.is_none() {
                return Err(denied("Refresh the selected worker registration first."));
            }
            if check.get("target_cap").is_none() {
                if let Some(cap) = assignment.unique_capability(&nodes, spec) {
                    spec.target_cap = cap.to_owned();
                }
            }
            batch
                .assignments
                .insert(spec.subtask_id.clone(), assignment);
        }
        Ok(batch)
    }
}

#[derive(Default)]
pub(super) struct Batch {
    pub coordinated: bool,
    assignments: BTreeMap<String, Assignment>,
}

impl Batch {
    pub(super) fn coordinated() -> Self {
        Self {
            coordinated: true,
            ..Self::default()
        }
    }

    pub(super) fn take(&mut self, id: &str) -> Option<Assignment> {
        self.assignments.remove(id)
    }

    pub(super) fn preserve(&mut self, id: String, value: Option<Assignment>) {
        if let Some(value) = value {
            self.assignments.insert(id, value);
        }
    }

    /// Retrying an existing batch cannot quietly remove the assigned Bot,
    /// relax a pin, or point it at a fresh pairing using the same device name.
    pub(super) fn validate_retry(&self, jobs: &[VerifyJobRecord], epoch: u32) -> Result<(), Error> {
        for job in jobs.iter().filter(|j| j.epoch == epoch) {
            let Some(previous) = &job.assignment else {
                continue;
            };
            if self.assignments.get(&job.subtask_id).is_none_or(|next| {
                previous.identity != next.identity || previous.registration != next.registration
            }) {
                return Err(denied(
                    "Keep all assigned Bots, roles and devices in order. Start a new batch to choose different targets.",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn requires_snapshot(&self, specs: &[SubtaskDispatchSpec]) -> bool {
        specs.is_empty()
            || specs.iter().any(|s| {
                !self.assignments.contains_key(&s.subtask_id)
                    || !s.mode.uses_model(s.command.as_deref(), &s.goal)
                    || !s.touch_paths.is_empty()
                    || s.access != VerifyAccessMode::ReadOnly
            })
    }

    pub(super) fn check_target(
        &self,
        spec: &SubtaskDispatchSpec,
        nodes: &[RegisteredNode],
        now: i64,
    ) -> Result<(), Error> {
        let Some(assignment) = self.assignments.get(&spec.subtask_id) else {
            return Ok(());
        };
        let model = spec.mode.uses_model(spec.command.as_deref(), &spec.goal);
        if nodes.iter().any(|r| {
            assignment.eligible_node(r, &spec.target_os, model, now)
                && r.node.supports_cap(&spec.target_cap)
        }) {
            return Ok(());
        }
        Err(denied(&format!(
            "{} has no eligible worker for this role, task and target. Use the OS and capability separately from nodes or omit unconstrained fields. Keep required Bots and devices.",
            spec.subtask_id
        )))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SharedBotError {
    Selection,
    Store,
    Unavailable,
    TooLarge,
}

/// Native, local preview only. The host never sees the list of choices.
pub(crate) fn available_publications(path: &Path) -> Result<Vec<Profile>, StoreError> {
    Store::with_existing_read_snapshot(path, |view| {
        let mut profiles = Vec::new();
        view.visit_bots_without_avatars(|id, bot| {
            if let Some(profile) = Profile::from_bot(bot, id, false) {
                profiles.push(profile.publication());
            }
            true
        })?;
        Ok(profiles)
    })
}

/// Resolve the private, immutable runner input from the same local v2 store.
/// Never trust a host to send the device's model selection or full duty.
pub(crate) fn resolve_shared_bot(path: &Path, expected: &Profile) -> Option<Profile> {
    Store::with_existing_read_snapshot(path, |view| expected.resolve_local(view))
        .ok()
        .flatten()
}

/// Recheck all advertised profiles in a single snapshot. Updating one Bot
/// withdraws only that Bot and never implicitly publishes its replacement.
pub(crate) fn current_publications(
    path: &Path,
    configured: &[Profile],
) -> Result<Vec<Profile>, StoreError> {
    Store::with_existing_read_snapshot(path, |view| {
        let mut current = Vec::with_capacity(configured.len());
        for item in configured {
            if item.resolve_local(view)?.is_some() {
                current.push(item.clone());
            }
        }
        Ok(current)
    })
}

/// Device owners must explicitly publish each named profile. Read the local
/// store only when requested and again at execution, outside the runner.
pub(crate) fn shared_bots_at(ids: &[String], path: &Path) -> Result<Vec<Profile>, SharedBotError> {
    let mut seen = BTreeSet::new();
    if ids.is_empty()
        || ids.len() > MAX_SHARED
        || ids.iter().any(|id| !label(id, 128) || !seen.insert(id))
        || !path.symlink_metadata().is_ok_and(|m| m.is_file())
    {
        return Err(SharedBotError::Selection);
    }
    let profiles = Store::with_existing_read_snapshot(path, |view| {
        let mut profiles = Vec::with_capacity(ids.len());
        for id in ids {
            let Some(profile) = Profile::load(view, id, false)? else {
                return Ok(None);
            };
            profiles.push(profile.publication());
        }
        Ok(Some(profiles))
    })
    .map_err(|_| SharedBotError::Store)?
    .ok_or(SharedBotError::Unavailable)?;
    if serde_json::to_vec(&profiles)
        .map_err(|_| SharedBotError::Store)?
        .len()
        > MAX_SHARED_BYTES
    {
        return Err(SharedBotError::TooLarge);
    }
    Ok(profiles)
}
