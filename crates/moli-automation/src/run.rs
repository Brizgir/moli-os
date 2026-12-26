//! One run: from the trigger, along the edges, one step at a time.
//! Every step is recorded and streamed (the editor lights the nodes up).

use std::sync::Arc;
use std::time::Duration;

use moli_core::{DeviceId, Notice, Origin, PointId, Value};
use moli_i18n::tr;
use moli_runtime::CommandError;
use moli_runtime::media::{Image, SnapshotError};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use tokio_util::sync::CancellationToken;

use crate::model::{Automation, Channel, DayNight, Op, Rule, Step, minutes_of};
use crate::{Automations, clock, decimal, fold, lock, store, yes_no};

/// Steps per run: a graph is small; more means something is wrong.
const MAX_STEPS: usize = 100;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Run {
    pub id: u64,
    pub automation: String,
    pub name: String,
    /// The trigger node.
    pub trigger: String,
    /// Why it started, in words.
    pub why: String,
    pub started: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
    pub status: RunStatus,
    #[serde(default)]
    pub dry: bool,
    pub steps: Vec<StepLog>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    Done,
    Failed,
    /// Replaced by a newer run, or switched off.
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepLog {
    pub node: String,
    pub at: u64,
    pub status: StepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Done,
    Failed,
    /// A dry run did not act.
    Simulated,
    Yes,
    No,
    Timeout,
    /// Waiting (only seen live).
    Waiting,
}

/// What the editor follows live.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Live {
    RunStarted {
        run: Run,
    },
    Step {
        run: u64,
        automation: String,
        step: StepLog,
    },
    RunEnded {
        run: Run,
    },
    Changed {
        automation: String,
    },
}

struct Ctx {
    text: Option<String>,
}

/// Runs `a` from the trigger `start`. Dry: conditions are read for real,
/// nothing acts and nothing waits.
pub(crate) async fn execute(
    autos: &Automations,
    a: &Automation,
    start: &str,
    why: String,
    dry: bool,
    token: CancellationToken,
    id: u64,
) -> Run {
    let mut run = Run {
        id,
        automation: a.id.clone(),
        name: a.name.clone(),
        trigger: start.to_owned(),
        why,
        started: moli_core::now_ms(),
        ended: None,
        status: RunStatus::Running,
        dry,
        steps: Vec::new(),
    };
    let _ = autos
        .0
        .live
        .send(crate::Live::RunStarted { run: run.clone() });
    let mut ctx = Ctx { text: None };
    let mut stack: Vec<String> = a
        .graph
        .next(start, "out")
        .iter()
        .rev()
        .map(|n| n.id.clone())
        .collect();
    let mut count = 0;
    let mut failed = false;
    while let Some(node_id) = stack.pop() {
        if token.is_cancelled() {
            run.status = RunStatus::Cancelled;
            break;
        }
        count += 1;
        if count > MAX_STEPS {
            failed = true;
            log(
                autos,
                &mut run,
                &node_id,
                StepStatus::Failed,
                Some(tr!("moteur.etape.trop_etapes")),
            );
            break;
        }
        let Some(node) = a.graph.node(&node_id) else {
            continue;
        };
        let (status, detail, port) =
            step(autos, a, &node.step, &node_id, &run, dry, &token, &mut ctx).await;
        if token.is_cancelled() && status == StepStatus::Waiting {
            run.status = RunStatus::Cancelled;
            break;
        }
        failed |= status == StepStatus::Failed;
        log(autos, &mut run, &node_id, status, detail);
        if let Some(port) = port {
            stack.extend(
                a.graph
                    .next(&node_id, port)
                    .iter()
                    .rev()
                    .map(|n| n.id.clone()),
            );
        }
    }
    if run.status == RunStatus::Cancelled
        && autos
            .0
            .shutting_down
            .load(std::sync::atomic::Ordering::Relaxed)
    {
        run.why = tr!("moteur.pourquoi.interrompu", pourquoi = run.why);
    }
    if run.status == RunStatus::Running {
        run.status = if failed {
            RunStatus::Failed
        } else {
            RunStatus::Done
        };
    }
    run.ended = Some(moli_core::now_ms());
    let recent: Vec<Run> = {
        let mut runs = lock(&autos.0.runs);
        runs.push_back(run.clone());
        while runs.len() > store::KEEP_RUNS {
            runs.pop_front();
        }
        runs.iter().cloned().collect()
    };
    {
        let _one = autos.0.runs_writing.lock().await;
        store::append_run(autos.0.runs_path.as_deref(), &run, recent).await;
    }
    let _ = autos
        .0
        .live
        .send(crate::Live::RunEnded { run: run.clone() });
    run
}

fn log(autos: &Automations, run: &mut Run, node: &str, status: StepStatus, detail: Option<String>) {
    let detail = detail.map(|d| {
        if d.chars().count() > 300 {
            d.chars().take(300).collect::<String>() + "…"
        } else {
            d
        }
    });
    let entry = StepLog {
        node: node.to_owned(),
        at: moli_core::now_ms(),
        status,
        detail,
    };
    let _ = autos.0.live.send(crate::Live::Step {
        run: run.id,
        automation: run.automation.clone(),
        step: entry.clone(),
    });
    run.steps.push(entry);
}

fn waiting(autos: &Automations, run: &Run, node: &str, detail: String) {
    let _ = autos.0.live.send(crate::Live::Step {
        run: run.id,
        automation: run.automation.clone(),
        step: StepLog {
            node: node.to_owned(),
            at: moli_core::now_ms(),
            status: StepStatus::Waiting,
            detail: Some(detail),
        },
    });
}

/// One step: (status, detail, port to follow — none stops this branch).
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn step(
    autos: &Automations,
    a: &Automation,
    step: &Step,
    node_id: &str,
    run: &Run,
    dry: bool,
    token: &CancellationToken,
    ctx: &mut Ctx,
) -> (StepStatus, Option<String>, Option<&'static str>) {
    let hub = &autos.0.hub;
    match step {
        Step::If { rules, all } => {
            let results: Vec<bool> = rules.iter().map(|r| holds(autos, r)).collect();
            let yes = if *all {
                results.iter().all(|r| *r)
            } else {
                results.iter().any(|r| *r)
            };
            if yes {
                (StepStatus::Yes, None, Some("yes"))
            } else {
                (StepStatus::No, None, Some("no"))
            }
        }
        Step::Set { point, value } => act(autos, a, point, Value::from_json(value), dry).await,
        Step::Toggle { point } => {
            let pid = PointId::from(point.as_str());
            let next = match hub.state(&pid).map(|s| s.value) {
                Some(Value::Bool(b)) => Value::Bool(!b),
                Some(Value::Text(t)) if t.eq_ignore_ascii_case("on") => Value::Text("OFF".into()),
                Some(Value::Text(t)) if t.eq_ignore_ascii_case("off") => Value::Text("ON".into()),
                _ => {
                    return (
                        StepStatus::Failed,
                        Some(tr!("moteur.etape.etat_inconnu")),
                        None,
                    );
                }
            };
            act(autos, a, point, next, dry).await
        }
        Step::Wait { seconds } => {
            if dry {
                return (
                    StepStatus::Simulated,
                    Some(tr!("moteur.etape.attendrait", secondes = seconds)),
                    Some("out"),
                );
            }
            waiting(autos, run, node_id, format!("{seconds} s"));
            tokio::select! {
                () = tokio::time::sleep(Duration::from_secs(*seconds)) => (StepStatus::Done, None, Some("out")),
                () = token.cancelled() => (StepStatus::Waiting, None, None),
            }
        }
        Step::WaitFor { rule, timeout_s } => {
            if holds(autos, rule) {
                return (StepStatus::Done, None, Some("ok"));
            }
            if dry {
                return (
                    StepStatus::Simulated,
                    Some(tr!("moteur.etape.attendrait_jusqua", secondes = timeout_s)),
                    Some("ok"),
                );
            }
            waiting(
                autos,
                run,
                node_id,
                tr!("moteur.etape.au_plus", secondes = timeout_s),
            );
            let mut events = hub.subscribe();
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            let deadline = tokio::time::sleep(Duration::from_secs(*timeout_s));
            tokio::pin!(deadline);
            loop {
                tokio::select! {
                    () = &mut deadline => return (StepStatus::Timeout, None, Some("timeout")),
                    () = token.cancelled() => return (StepStatus::Waiting, None, None),
                    _ = events.recv() => {}
                    _ = tick.tick() => {}
                }
                if holds(autos, rule) {
                    return (StepStatus::Done, None, Some("ok"));
                }
            }
        }
        Step::Notify {
            title,
            message,
            channels,
            image,
        } => {
            let text = render(autos, message, ctx);
            let title = title.as_deref().map(|t| render(autos, t, ctx));
            if dry {
                return (StepStatus::Simulated, Some(text), Some("out"));
            }
            match notify(autos, a, title, &text, channels, image.as_deref()).await {
                // A message gone without its image is still gone: the step
                // says why the image stayed home, and the run goes on.
                Ok(None) => (StepStatus::Done, Some(text), Some("out")),
                Ok(Some(note)) => (
                    StepStatus::Done,
                    Some(format!("{text}\n({note})")),
                    Some("out"),
                ),
                Err(e) => (StepStatus::Failed, Some(e.to_string()), Some("out")),
            }
        }
        Step::Write { prompt } => {
            if dry {
                ctx.text = Some(tr!("moteur.etape.texte_moli"));
                return (
                    StepStatus::Simulated,
                    Some(tr!("moteur.etape.moli_ecrirait")),
                    Some("out"),
                );
            }
            let Some(writer) = autos.writer() else {
                return (
                    StepStatus::Failed,
                    Some(tr!("moteur.etape.moli_absent")),
                    None,
                );
            };
            let prompt = render_without(autos, prompt, ctx, |key| writer.withholds(key));
            match tokio::time::timeout(Duration::from_secs(60), writer.write(prompt)).await {
                Ok(Ok(text)) => {
                    let short: String = text.chars().take(120).collect();
                    ctx.text = Some(text);
                    (StepStatus::Done, Some(short), Some("out"))
                }
                Ok(Err(e)) => (StepStatus::Failed, Some(e.to_string()), None),
                Err(_) => (
                    StepStatus::Failed,
                    Some(tr!("moteur.etape.moli_lent")),
                    None,
                ),
            }
        }
        // Triggers are where runs start, not steps.
        _ => (
            StepStatus::Failed,
            Some(tr!("moteur.etape.declencheur_milieu")),
            None,
        ),
    }
}

async fn act(
    autos: &Automations,
    a: &Automation,
    point: &str,
    value: Value,
    dry: bool,
) -> (StepStatus, Option<String>, Option<&'static str>) {
    if dry {
        return (
            StepStatus::Simulated,
            Some(format!("→ {}", show(&value))),
            Some("out"),
        );
    }
    let pid = PointId::from(point);
    match autos
        .0
        .hub
        .command(
            &pid,
            value.clone(),
            Origin::Automation,
            Some(a.name.clone()),
        )
        .await
    {
        Ok(()) => (
            StepStatus::Done,
            Some(format!("→ {}", show(&value))),
            Some("out"),
        ),
        Err(CommandError::NeedsApproval { reason, .. }) => (
            StepStatus::Failed,
            Some(tr!("moteur.etape.retenu", raison = reason)),
            None,
        ),
        Err(e) => (StepStatus::Failed, Some(e.to_string()), None),
    }
}

fn show(v: &Value) -> String {
    match v {
        Value::Bool(b) => yes_no(*b),
        Value::Int(i) => i.to_string(),
        Value::Float(f) => decimal(&format!("{f}")),
        Value::Text(t) => t.to_string(),
        Value::Null => "—".into(),
    }
}

// ---- rules ---------------------------------------------------------------------

/// Same value, loosely: ON ≡ true, numbers by value, text without case.
pub(crate) fn same(current: &Value, wanted: &Json) -> bool {
    let truth = |v: &Value| match v {
        Value::Bool(b) => Some(*b),
        Value::Text(t) if t.eq_ignore_ascii_case("on") => Some(true),
        Value::Text(t) if t.eq_ignore_ascii_case("off") => Some(false),
        _ => None,
    };
    let wanted_v = Value::from_json(wanted);
    if let (Some(a), Some(b)) = (truth(current), truth(&wanted_v)) {
        return a == b;
    }
    if let (Some(a), Some(b)) = (current.as_f64(), wanted_v.as_f64()) {
        return (a - b).abs() < 1e-9;
    }
    match (current, &wanted_v) {
        (Value::Text(a), Value::Text(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    }
}

pub(crate) fn holds(autos: &Automations, rule: &Rule) -> bool {
    match rule {
        Rule::State { point, op, value } => {
            let Some(current) = autos
                .0
                .hub
                .state(&PointId::from(point.as_str()))
                .map(|s| s.value)
            else {
                return false;
            };
            if matches!(current, Value::Null) {
                return false;
            }
            match op {
                Op::Eq => same(&current, value),
                Op::Ne => !same(&current, value),
                _ => {
                    let (Some(c), Some(v)) = (current.as_f64(), value.as_f64()) else {
                        return false;
                    };
                    match op {
                        Op::Gt => c > v,
                        Op::Ge => c >= v,
                        Op::Lt => c < v,
                        _ => c <= v,
                    }
                }
            }
        }
        Rule::Time {
            after,
            before,
            days,
        } => {
            let now = jiff::Timestamp::now().to_zoned(autos.0.tz.clone());
            let m =
                u32::from(now.hour().unsigned_abs()) * 60 + u32::from(now.minute().unsigned_abs());
            if !day_ok(days, &now) {
                return false;
            }
            in_window(
                m,
                after.as_deref().and_then(minutes_of),
                before.as_deref().and_then(minutes_of),
            )
        }
        Rule::Sun { is } => {
            let day = autos.is_day();
            if *is == DayNight::Day { day } else { !day }
        }
    }
}

pub(crate) fn day_ok(days: &[u8], now: &jiff::Zoned) -> bool {
    let today = u8::try_from(now.weekday().to_monday_one_offset()).unwrap_or(1);
    days.is_empty() || days.contains(&today)
}

/// Overnight windows (22:00 → 06:00) wrap around midnight.
pub(crate) fn in_window(m: u32, after: Option<u32>, before: Option<u32>) -> bool {
    match (after, before) {
        (Some(a), Some(b)) if a <= b => a <= m && m < b,
        (Some(a), Some(b)) => m >= a || m < b,
        (Some(a), None) => m >= a,
        (None, Some(b)) => m < b,
        (None, None) => true,
    }
}

impl Automations {
    /// Sun up, from the house's position, else from a weather `daylight`.
    pub(crate) fn is_day(&self) -> bool {
        if let (Some(lat), Some(lon)) = (self.0.config.latitude, self.0.config.longitude) {
            // From where the sun stands: a polar day is day all along.
            return crate::sun::is_up(jiff::Timestamp::now(), lat, lon);
        }
        self.0
            .hub
            .snapshot()
            .devices
            .iter()
            .find_map(|d| d.state.get("daylight").map(|s| s.value.clone()))
            .is_some_and(|v| matches!(v, Value::Bool(true)))
    }
}

// ---- messages ------------------------------------------------------------------

/// `{{texte}}`, `{{heure}}`, `{{<device>/<key>}}` (value and unit).
fn render(autos: &Automations, template: &str, ctx: &Ctx) -> String {
    render_without(autos, template, ctx, |_| false)
}

/// `render`, the values whose key is `withheld` left « ? ».
fn render_without(
    autos: &Automations,
    template: &str,
    ctx: &Ctx,
    withheld: impl Fn(&str) -> bool,
) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let Some(len) = rest[start + 2..].find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let key = rest[start + 2..start + 2 + len].trim();
        out.push_str(&fill(autos, key, ctx, &withheld));
        rest = &rest[start + 2 + len + 2..];
    }
    out.push_str(rest);
    out
}

fn fill(autos: &Automations, key: &str, ctx: &Ctx, withheld: &dyn Fn(&str) -> bool) -> String {
    match key {
        "texte" | "text" => ctx.text.clone().unwrap_or_default(),
        "heure" => {
            let now = jiff::Timestamp::now().to_zoned(autos.0.tz.clone());
            clock(now.hour(), now.minute())
        }
        point if point.contains('/') => {
            let pid = PointId::from(point);
            if pid.split().is_some_and(|(_, k)| withheld(k)) {
                return "?".into();
            }
            let unit = pid.split().and_then(|(d, k)| {
                autos.0.hub.device(&d).and_then(|v| {
                    v.device
                        .points
                        .iter()
                        .find(|p| *p.key == *k)
                        .and_then(|p| p.unit.as_ref().map(|u| u.symbol().to_owned()))
                })
            });
            match autos.0.hub.state(&pid).map(|s| s.value) {
                Some(Value::Float(f)) => {
                    let rounded = (f * 10.0).round() / 10.0;
                    format!(
                        "{}{}",
                        decimal(&rounded.to_string()),
                        unit.map(|u| format!(" {u}")).unwrap_or_default()
                    )
                }
                Some(v) => format!(
                    "{}{}",
                    show(&v),
                    unit.map(|u| format!(" {u}")).unwrap_or_default()
                ),
                None => "?".into(),
            }
        }
        _ => String::new(),
    }
}

/// Every channel is tried, whatever happens to the others: a speaker that
/// does not answer never keeps the Telegram message from leaving. Voice and
/// Telegram are commands like any other (journaled, as this automation).
async fn notify(
    autos: &Automations,
    a: &Automation,
    title: Option<String>,
    message: &str,
    channels: &[Channel],
    image: Option<&str>,
) -> anyhow::Result<Option<String>> {
    let messengers = autos.messengers();
    if channels.contains(&Channel::Maison) || messengers.is_empty() {
        autos.0.hub.notice(Notice {
            title: title.clone(),
            message: message.to_owned(),
            from: Some(a.name.clone()),
            ts: moli_core::now_ms(),
        });
    }
    let mut failures = Vec::new();
    let mut note = None;
    let telegram = channels.contains(&Channel::Telegram) && !messengers.is_empty();
    let heading = title.unwrap_or_else(|| a.name.clone());
    // The camera's image, once for every channel that carries one; only when
    // one of them is asked. Late or missing, the text leaves without it; on
    // Telegram a late one then follows by itself.
    let picture = match image {
        Some(camera) if telegram || channels.contains(&Channel::Telephone) => {
            let late = telegram.then_some(messengers.as_slice());
            let (picture, why) = joined(autos, a, camera, &heading, late).await;
            note = why;
            picture
        }
        _ => None,
    };
    let dated = picture
        .as_deref()
        .and_then(|image| taken_before(autos, image));
    let body = match dated {
        Some(when) => format!("{heading}\n{message}\n{when}"),
        None => format!("{heading}\n{message}"),
    };
    let mut say =
        async |points: Vec<PointId>, text: String, what: &str, picture: Option<&Arc<Image>>| {
            for point in points {
                let value = Value::Text(text.clone().into());
                let hub = &autos.0.hub;
                let sent = match picture {
                    Some(image) => {
                        hub.command_with_image(
                            &point,
                            value,
                            Origin::Automation,
                            Some(a.name.clone()),
                            Arc::clone(image),
                        )
                        .await
                    }
                    None => {
                        hub.command(&point, value, Origin::Automation, Some(a.name.clone()))
                            .await
                    }
                };
                if let Err(e) = sent {
                    failures.push(tr!(
                        "moteur.canal.echec",
                        canal = what,
                        point = point,
                        erreur = e
                    ));
                }
            }
        };
    if channels.contains(&Channel::Voix) {
        let text: String = message.chars().take(500).collect();
        say(autos.speakers(), text, &tr!("moteur.canal.annonce"), None).await;
    }
    if channels.contains(&Channel::Telegram) {
        say(messengers, body.clone(), "Telegram", picture.as_ref()).await;
    }
    if channels.contains(&Channel::Telephone) {
        say(
            autos.phones(),
            body,
            &tr!("moteur.canal.telephone"),
            picture.as_ref(),
        )
        .await;
    }
    if failures.is_empty() {
        Ok(note)
    } else {
        anyhow::bail!("{}", fold(failures, "moteur.liste.point_virgule"))
    }
}

/// How long a message waits for its camera's image: the text matters more.
const SNAPSHOT_WAIT: Duration = Duration::from_secs(5);
/// The same when a late image can follow the text (Telegram): just enough
/// for a camera that answers at once, so both make one message.
const BEFORE_THE_TEXT: Duration = Duration::from_millis(1500);
/// An image taken this long before the message says when it was taken: a
/// doorbell on battery may only have an older one to give.
const OLD_IMAGE: i64 = 60_000;
/// On Telegram, an image from further back shows what was there before the
/// alert: a new one is awaited.
const BEFORE_IT: i64 = 10_000;

/// The image of `camera` for a message, or what the step says about it.
/// `late`: the chats a late image follows to (none: it is waited for a
/// little longer, then left).
async fn joined(
    autos: &Automations,
    a: &Automation,
    camera: &str,
    heading: &str,
    late: Option<&[PointId]>,
) -> (Option<Arc<Image>>, Option<String>) {
    let wait = if late.is_some() {
        BEFORE_THE_TEXT
    } else {
        SNAPSHOT_WAIT
    };
    let asked = jiff::Timestamp::now().as_millisecond();
    let why = match (snapshot(autos, camera, wait, asked).await, late) {
        // An old one is no news: a new one is asked for, and follows.
        (Snapshot::Here(image), Some(chats)) if is_old(&image, asked) => {
            let coming = tokio::spawn(async move { Ok(Arc::unwrap_or_clone(image)) });
            follows(autos, a, camera, heading, chats, coming, asked);
            return (None, Some(tr!("moteur.canal.image_suit", camera = camera)));
        }
        (Snapshot::Here(image), _) => return (Some(image), None),
        (Snapshot::Late(coming), Some(chats)) => {
            follows(autos, a, camera, heading, chats, coming, asked);
            return (None, Some(tr!("moteur.canal.image_suit", camera = camera)));
        }
        (Snapshot::Late(_), None) => tr!("moteur.canal.image_trop_lente"),
        (Snapshot::Missing(why), _) => why,
    };
    let note = tr!("moteur.canal.sans_image", camera = camera, erreur = why);
    (None, Some(note))
}

/// Leaves [`follow`] to send the image that is still to come.
fn follows(
    autos: &Automations,
    a: &Automation,
    camera: &str,
    heading: &str,
    chats: &[PointId],
    coming: Coming,
    asked: i64,
) {
    tokio::spawn(follow(
        autos.clone(),
        a.name.clone(),
        heading.to_owned(),
        chats.to_vec(),
        DeviceId::from(camera),
        coming,
        asked,
    ));
}

/// Whether an image was taken long before the message that asked for it.
fn is_old(image: &Image, asked: i64) -> bool {
    image.taken.is_some_and(|taken| asked - taken > BEFORE_IT)
}

/// An image being fetched.
type Coming = tokio::task::JoinHandle<Result<Image, SnapshotError>>;

/// What became of the image asked for a message.
enum Snapshot {
    Here(Arc<Image>),
    /// Not there after the wait; still on its way.
    Late(Coming),
    /// None will come, and why.
    Missing(String),
}

/// One image from `camera` for a message, waited for `wait` at most.
async fn snapshot(autos: &Automations, camera: &str, wait: Duration, asked: i64) -> Snapshot {
    let device = DeviceId::from(camera);
    // Read again as it leaves: a camera moved into a protected room since
    // the approval gives no image.
    if let Some(protection) = autos.0.hub.protected_room(&device) {
        tracing::warn!(
            camera,
            protection,
            "notify: protected camera, message sent without its image"
        );
        return Snapshot::Missing(tr!("moteur.canal.image_protegee", piece = protection));
    }
    let hub = autos.0.hub.clone();
    let mut coming = tokio::spawn(async move { hub.camera_image_since(&device, asked).await });
    match tokio::time::timeout(wait, &mut coming).await {
        Ok(done) => match fetched(done) {
            Ok(image) => Snapshot::Here(image),
            Err(why) => {
                tracing::warn!(camera, why, "notify: message sent without its image");
                Snapshot::Missing(why)
            }
        },
        Err(_) => Snapshot::Late(coming),
    }
}

fn fetched(
    done: Result<Result<Image, SnapshotError>, tokio::task::JoinError>,
) -> Result<Arc<Image>, String> {
    match done {
        Ok(Ok(image)) => Ok(Arc::new(image)),
        Ok(Err(e)) => Err(e.to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// « Image prise à 19 h 43 », for an image older than the message.
fn taken_before(autos: &Automations, image: &Image) -> Option<String> {
    let taken = image.taken?;
    let now = jiff::Timestamp::now().as_millisecond();
    if now - taken < OLD_IMAGE {
        return None;
    }
    let at = jiff::Timestamp::from_millisecond(taken)
        .ok()?
        .to_zoned(autos.0.tz.clone());
    let hour = clock(at.hour(), at.minute());
    // Another day's image must not pass for this one's.
    if at.date() == jiff::Timestamp::now().to_zoned(autos.0.tz.clone()).date() {
        Some(tr!("moteur.canal.image_prise", heure = hour))
    } else {
        Some(tr!("moteur.canal.image_ancienne", heure = hour))
    }
}

/// The image that came after its text, sent alone to the same chats (the
/// hub gives up on a camera by itself after 20 s). An image from before the
/// message is not sent again and again: the camera is asked for a new one,
/// and the chats are told if it gave none.
async fn follow(
    autos: Automations,
    actor: String,
    heading: String,
    messengers: Vec<PointId>,
    camera: DeviceId,
    coming: Coming,
    asked: i64,
) {
    let mut got = fetched(coming.await);
    for wait in autos.0.config.image_again {
        if got.as_ref().is_ok_and(|image| !is_old(image, asked)) {
            break;
        }
        tokio::time::sleep(wait).await;
        if autos.0.hub.protected_room(&camera).is_some() {
            return;
        }
        got = fetched(Ok(autos.0.hub.camera_image_since(&camera, asked).await));
    }
    let image = match got {
        Ok(image) => image,
        Err(why) => {
            tracing::warn!(camera = %camera, why, "notify: the image never came");
            return;
        }
    };
    // Its room may have been protected meanwhile.
    if autos.0.hub.protected_room(&camera).is_some() {
        return;
    }
    let old = is_old(&image, asked);
    if old {
        tracing::warn!(camera = %camera, "notify: the camera gave no new image");
    }
    let text = if old {
        format!("{heading}\n{}", tr!("moteur.canal.pas_de_nouvelle"))
    } else {
        heading
    };
    for point in messengers {
        let value = Value::Text(text.clone().into());
        let hub = &autos.0.hub;
        let by = Some(actor.clone());
        let sent = if old {
            hub.command(&point, value, Origin::Automation, by).await
        } else {
            hub.command_with_image(&point, value, Origin::Automation, by, Arc::clone(&image))
                .await
        };
        if let Err(e) = sent {
            tracing::warn!(point = %point, error = %e, "notify: late image not sent");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_wrap_around_midnight() {
        let at = |s: &str| minutes_of(s);
        assert!(in_window(23 * 60, at("22:00"), at("06:00")));
        assert!(in_window(5 * 60, at("22:00"), at("06:00")));
        assert!(!in_window(12 * 60, at("22:00"), at("06:00")));
        assert!(in_window(12 * 60, at("08:00"), at("18:00")));
        assert!(!in_window(18 * 60, at("08:00"), at("18:00")));
    }

    #[test]
    fn values_compare_loosely() {
        assert!(same(&Value::Text("ON".into()), &Json::Bool(true)));
        assert!(same(&Value::Bool(false), &Json::String("off".into())));
        assert!(same(&Value::Int(21), &serde_json::json!(21.0)));
        assert!(same(
            &Value::Text("Cool".into()),
            &Json::String("cool".into())
        ));
        assert!(!same(&Value::Bool(true), &Json::Bool(false)));
    }
}
