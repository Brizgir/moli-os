//! Telegram set up from the dashboard: a person gives the bot's token, then
//! opens a link on their phone. The link carries a random code; whoever
//! sends it back to the bot is written to from then on. Nobody types an
//! identifier, and a stranger who finds the bot gets nothing.
//!
//! The token and the conversations live in Moli's encrypted store. A house
//! that never set Telegram up runs no driver for it.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use moli_core::InstanceId;
use moli_runtime::{BoxFuture, Driver, DriverCtx, Hub, spawn_driver};
use serde::Serialize;
use serde_json::{Value as Json, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::{MAX_CHATS, Post, call, publish, refused, token_ok};

/// The instance of the Telegram set up from the dashboard.
pub const INSTANCE: &str = "telegram";
const TOKEN: &str = "token";
const CHATS: &str = "chats";
/// How long a link opens the door.
const LINK_LASTS: Duration = Duration::from_secs(15 * 60);
/// How long Telegram holds a question open (its « long polling »).
const LISTEN: u64 = 20;
const RETRY: Duration = Duration::from_secs(5);

/// Why a person's gesture was refused.
#[derive(Debug)]
pub enum Refused {
    /// No encrypted store to keep the token in.
    NoVault,
    /// Not what BotFather hands out.
    BadToken,
    /// No bot answering yet: no link to give.
    NoBot,
    /// Ten conversations already.
    Full,
    Failed(std::io::Error),
}

impl From<std::io::Error> for Refused {
    fn from(e: std::io::Error) -> Self {
        Self::Failed(e)
    }
}

/// What the dashboard shows. Never the token; the link only for a person.
#[derive(Debug, Serialize)]
pub struct Status {
    /// A token can be kept here.
    pub available: bool,
    pub token: bool,
    pub bot: Option<String>,
    pub chats: usize,
    pub problem: Option<String>,
    pub link: Option<String>,
}

struct Pairing {
    code: String,
    until: Instant,
}

#[derive(Default)]
struct Live {
    bot: Option<String>,
    problem: Option<String>,
    pairing: Option<Pairing>,
    running: bool,
}

struct Inner {
    hub: Hub,
    instance: InstanceId,
    cancel: CancellationToken,
    live: Mutex<Live>,
    changed: Notify,
}

/// Shared by the API (a person's gestures) and the driver.
#[derive(Clone)]
pub struct Setup(Arc<Inner>);

impl std::fmt::Debug for Setup {
    // Never the pairing code.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Setup")
    }
}

impl Setup {
    /// Starts the driver at once when a token is already filed.
    #[must_use]
    pub fn open(hub: &Hub, cancel: CancellationToken) -> Self {
        let setup = Self(Arc::new(Inner {
            hub: hub.clone(),
            instance: InstanceId::from(INSTANCE),
            cancel,
            live: Mutex::default(),
            changed: Notify::new(),
        }));
        if setup.token().is_some() {
            setup.start();
        }
        setup
    }

    fn live(&self) -> MutexGuard<'_, Live> {
        self.0.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start(&self) {
        if std::mem::replace(&mut self.live().running, true) {
            return;
        }
        spawn_driver(
            &self.0.hub,
            self.0.instance.clone(),
            Arc::new(FromDashboard(self.clone())),
            self.0.cancel.clone(),
        );
    }

    /// Nothing learnt from the bot before is true any more.
    fn start_over(&self) {
        let mut live = self.live();
        *live = Live {
            running: live.running,
            ..Live::default()
        };
    }

    fn token(&self) -> Option<String> {
        self.0
            .hub
            .secret(&self.0.instance, TOKEN)
            .filter(|t| token_ok(t))
    }

    fn chats(&self) -> Vec<i64> {
        self.0
            .hub
            .secret(&self.0.instance, CHATS)
            .and_then(|c| serde_json::from_str(&c).ok())
            .unwrap_or_default()
    }

    async fn keep_chats(&self, chats: &[i64]) -> std::io::Result<()> {
        self.0
            .hub
            .store_secret(&self.0.instance, CHATS, &json!(chats).to_string())
            .await
    }

    /// The code being waited for, while its link lasts.
    fn code(&self) -> Option<String> {
        let mut live = self.live();
        if live
            .pairing
            .as_ref()
            .is_some_and(|p| p.until <= Instant::now())
        {
            live.pairing = None;
        }
        live.pairing.as_ref().map(|p| p.code.clone())
    }

    #[must_use]
    pub fn status(&self, person: bool) -> Status {
        let code = self.code();
        let live = self.live();
        Status {
            available: self.0.hub.has_secret_store(),
            token: self.token().is_some(),
            bot: live.bot.clone(),
            chats: self.chats().len(),
            problem: live.problem.clone(),
            link: match (&live.bot, code) {
                (Some(bot), Some(code)) if person => {
                    Some(format!("https://t.me/{bot}?start={code}"))
                }
                _ => None,
            },
        }
    }

    /// The bot's token, given by a person. Another bot has other
    /// conversations: those of the one before are forgotten first.
    pub async fn set_token(&self, token: &str) -> Result<(), Refused> {
        let token = token.trim();
        if !self.0.hub.has_secret_store() {
            return Err(Refused::NoVault);
        }
        if !token_ok(token) {
            return Err(Refused::BadToken);
        }
        if self.token().as_deref() != Some(token) {
            self.keep_chats(&[]).await?;
            self.0
                .hub
                .store_secret(&self.0.instance, TOKEN, token)
                .await?;
        }
        self.start_over();
        self.start();
        self.0.changed.notify_one();
        Ok(())
    }

    /// Opens the door to one more conversation, for a quarter of an hour.
    pub fn pair(&self) -> Result<(), Refused> {
        if self.chats().len() >= MAX_CHATS {
            return Err(Refused::Full);
        }
        let mut live = self.live();
        if live.bot.is_none() {
            return Err(Refused::NoBot);
        }
        let code = moli_net::multipart::random_word().ok_or(Refused::NoBot)?;
        live.pairing = Some(Pairing {
            code,
            until: Instant::now() + LINK_LASTS,
        });
        drop(live);
        self.0.changed.notify_one();
        Ok(())
    }

    /// Forgets the bot and everyone it wrote to.
    pub async fn forget(&self) -> Result<(), Refused> {
        if !self.0.hub.has_secret_store() {
            return Err(Refused::NoVault);
        }
        for name in [TOKEN, CHATS] {
            self.0.hub.forget_secret(&self.0.instance, name).await?;
        }
        self.start_over();
        self.0.changed.notify_one();
        Ok(())
    }

    /// Someone sent the code back: written to from now on.
    async fn welcome(&self, chat: i64) -> std::io::Result<()> {
        let mut chats = self.chats();
        if !chats.contains(&chat) && chats.len() < MAX_CHATS {
            chats.push(chat);
            self.keep_chats(&chats).await?;
        }
        self.live().pairing = None;
        Ok(())
    }
}

struct FromDashboard(Setup);

impl Driver for FromDashboard {
    fn kind(&self) -> &'static str {
        "telegram"
    }

    fn run<'a>(&'a self, ctx: &'a mut DriverCtx) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(run(&self.0, ctx))
    }
}

/// Until a person changes something. `false`: shutting down.
async fn changed(setup: &Setup, ctx: &DriverCtx) -> bool {
    tokio::select! {
        () = ctx.cancelled() => false,
        () = setup.0.changed.notified() => true,
    }
}

fn hide(ctx: &DriverCtx) {
    for id in ctx.devices() {
        ctx.remove_device(&id);
    }
}

async fn run(setup: &Setup, ctx: &mut DriverCtx) -> anyhow::Result<()> {
    loop {
        let Some(token) = setup.token() else {
            hide(ctx);
            ctx.wait_for(moli_i18n::tr!("pilotes.telegram.jeton_a_donner"));
            if !changed(setup, ctx).await {
                return Ok(());
            }
            continue;
        };
        let me = match call(&token, "getMe", &json!({})).await {
            Ok(me) => me,
            // A refused token will not get better by asking again.
            Err(e) if refused(&e) => {
                let why = moli_i18n::tr!("pilotes.telegram.jeton_refuse_ici");
                hide(ctx);
                setup.live().problem = Some(why.clone());
                ctx.wait_for(why);
                if !changed(setup, ctx).await {
                    return Ok(());
                }
                continue;
            }
            Err(e) => {
                setup.live().problem = Some(e.to_string());
                return Err(e);
            }
        };
        let bot = me["username"].as_str().unwrap_or("bot").to_owned();
        {
            let mut live = setup.live();
            live.bot = Some(bot.clone());
            live.problem = None;
        }
        if !serve(setup, ctx, &token, &bot).await? {
            return Ok(());
        }
    }
}

/// Messages out, and the code coming back, until the token changes.
/// `false`: shutting down.
async fn serve(setup: &Setup, ctx: &mut DriverCtx, token: &str, bot: &str) -> anyhow::Result<bool> {
    let mut offset = None;
    let post = Post::new(ctx, token);
    loop {
        let chats = setup.chats();
        if chats.is_empty() {
            hide(ctx);
            ctx.wait_for(moli_i18n::tr!("pilotes.telegram.personne"));
        } else {
            publish(ctx, bot);
            ctx.ready();
        }
        let code = setup.code();
        let heard = tokio::select! {
            command = ctx.next_command() => {
                let Some(command) = command else {
                    return Ok(false);
                };
                post.handle(command, &chats).await;
                continue;
            }
            () = setup.0.changed.notified() => {
                if setup.token().as_deref() != Some(token) {
                    return Ok(true);
                }
                continue;
            }
            // Dropped by an order or a gesture without harm: what it would
            // have heard is heard again (the offset only moves once read).
            heard = listen(token, offset, code.as_deref()) => heard,
        };
        match heard {
            Ok(heard) => {
                offset = heard.next.or(offset);
                if let Some(chat) = heard.chat {
                    setup.welcome(chat).await?;
                    let hello = moli_i18n::tr!("pilotes.telegram.bienvenue");
                    if let Err(e) = crate::send(token, &[chat], &hello, None).await {
                        tracing::warn!(error = %e, "telegram: welcome not sent");
                    }
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "telegram: not listening");
                tokio::select! {
                    () = ctx.cancelled() => return Ok(false),
                    () = tokio::time::sleep(RETRY) => {}
                }
            }
        }
    }
}

#[derive(Debug, Default, PartialEq)]
struct Heard {
    /// Where to go on from.
    next: Option<i64>,
    /// Who sent the code back.
    chat: Option<i64>,
}

/// What people wrote to the bot, only while a link waits. Without one, never
/// answers: Moli does not read what is written to it.
async fn listen(token: &str, offset: Option<i64>, code: Option<&str>) -> anyhow::Result<Heard> {
    let Some(code) = code else {
        return std::future::pending().await;
    };
    // A few at a time: long messages from strangers must not fill the answer.
    let mut ask = json!({ "timeout": LISTEN, "limit": 10, "allowed_updates": ["message"] });
    if let Some(offset) = offset {
        ask["offset"] = json!(offset);
    }
    let answer = crate::exchange(
        token,
        "getUpdates",
        "application/json",
        ask.to_string().into_bytes(),
        Duration::from_secs(LISTEN + 10),
    )
    .await?;
    Ok(heard(&answer, code))
}

/// The code, sent back in a private conversation: `/start <code>`.
fn heard(updates: &Json, code: &str) -> Heard {
    let mut heard = Heard::default();
    for update in updates.as_array().into_iter().flatten() {
        if let Some(id) = update["update_id"].as_i64() {
            heard.next = heard.next.max(id.checked_add(1));
        }
        let message = &update["message"];
        let said = message["text"].as_str().unwrap_or_default().trim();
        if said.strip_prefix("/start ").map(str::trim) == Some(code)
            // A group would show the house's messages to all its members.
            && message["chat"]["type"] == "private"
            && let Some(chat) = message["chat"]["id"].as_i64()
        {
            heard.chat = Some(chat);
        }
    }
    heard
}

#[cfg(test)]
mod tests {
    use super::*;
    use moli_runtime::{HubOptions, MasterKey};

    const TOKEN_LIKE: &str = "123456:abcdefghijabcdefghijabcdefghijabcde";

    fn said(id: i64, chat: i64, kind: &str, text: &str) -> Json {
        json!({ "update_id": id, "message": { "text": text, "chat": { "id": chat, "type": kind } } })
    }

    #[test]
    fn only_the_code_in_a_private_conversation_opens_the_door() {
        let all = json!([
            said(7, 1, "private", "bonjour"),
            said(8, 2, "private", "/start"),
            said(9, 3, "private", "/start autrecode"),
            said(10, -4, "group", "/start lecode"),
            { "update_id": 11 },
        ]);
        assert_eq!(
            heard(&all, "lecode"),
            Heard {
                next: Some(12),
                chat: None
            }
        );
        let one = json!([said(12, 5, "private", "/start lecode")]);
        assert_eq!(
            heard(&one, "lecode"),
            Heard {
                next: Some(13),
                chat: Some(5)
            }
        );
        assert_eq!(heard(&json!([]), "lecode"), Heard::default());
    }

    fn house(name: &str) -> (std::path::PathBuf, Hub) {
        let dir = std::env::temp_dir().join(format!("moli-telegram-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let hub = Hub::new(HubOptions {
            secrets: Some((dir.join("secrets.enc"), MasterKey::new("ab".repeat(32)))),
            ..HubOptions::default()
        })
        .unwrap();
        (dir, hub)
    }

    #[tokio::test]
    async fn a_person_pairs_then_forgets() {
        let (dir, hub) = house("pairs");
        // Cancelled: the driver never calls Telegram.
        let cancel = CancellationToken::new();
        cancel.cancel();
        let setup = Setup::open(&hub, cancel);
        assert!(!setup.status(true).token);
        assert!(matches!(
            setup.set_token("pas un jeton").await,
            Err(Refused::BadToken)
        ));
        setup.set_token(TOKEN_LIKE).await.unwrap();
        assert!(matches!(setup.pair(), Err(Refused::NoBot)));

        setup.live().bot = Some("maison_bot".into());
        setup.pair().unwrap();
        let link = setup.status(true).link.unwrap();
        assert!(link.starts_with("https://t.me/maison_bot?start="));
        // Telegram takes 64 letters, digits, - and _ at most.
        let code = link.split('=').next_back().unwrap();
        assert!((32..=64).contains(&code.len()));
        assert!(code.bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_eq!(setup.status(false).link, None, "a person only");

        setup.welcome(42).await.unwrap();
        assert_eq!(setup.chats(), vec![42]);
        assert_eq!(setup.status(true).link, None, "a link serves once");

        // The same token again keeps the conversations, another does not.
        setup.set_token(TOKEN_LIKE).await.unwrap();
        assert_eq!(setup.chats(), vec![42]);
        setup
            .set_token(&TOKEN_LIKE.replace("123456", "654321"))
            .await
            .unwrap();
        assert!(setup.chats().is_empty());

        setup.welcome(42).await.unwrap();
        setup.forget().await.unwrap();
        let status = setup.status(true);
        assert!(!status.token && status.chats == 0 && status.bot.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_link_does_not_last() {
        let (dir, hub) = house("lasts");
        let setup = Setup::open(&hub, CancellationToken::new());
        setup.live().bot = Some("maison_bot".into());
        setup.pair().unwrap();
        setup.live().pairing.as_mut().unwrap().until = Instant::now();
        assert_eq!(setup.code(), None);
        assert_eq!(setup.status(true).link, None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn without_a_store_no_token_is_taken() {
        let hub = Hub::new(HubOptions::default()).unwrap();
        let setup = Setup::open(&hub, CancellationToken::new());
        assert!(!setup.status(true).available);
        assert!(matches!(
            setup.set_token(TOKEN_LIKE).await,
            Err(Refused::NoVault)
        ));
    }
}
