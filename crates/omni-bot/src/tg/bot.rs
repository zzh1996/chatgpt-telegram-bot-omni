//! One Telegram bot connection (MTProto via grammers).

use std::num::NonZeroUsize;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use grammers_client::Client;
use grammers_client::client::UpdateStream;
use grammers_mtsender::{
    ConnectionParams, InvocationError, RetryContext, RetryPolicy, SenderPool, SenderPoolFatHandle, UpdatesConfiguration,
};
use grammers_session::Session as _;
use grammers_session::types::{PeerId, PeerInfo, PeerKind, PeerRef};
use grammers_tl_types as tl;
use parking_lot::RwLock;
use rusqlite::params;
use tracing::{info, warn};

use super::gate::Gates;
use super::tl_extra::SetBotSettings;
use crate::config::BotConfig;
use crate::store::Db;
use crate::store::session::BotSession;

/// Library-level retry for everything except message operations (which use
/// [`BotConn::invoke_once`]): short flood waits and transient I/O errors.
/// Longer flood waits are surfaced to callers.
struct Policy;

impl RetryPolicy for Policy {
    fn should_retry(&self, ctx: &RetryContext) -> ControlFlow<(), Duration> {
        match &ctx.error {
            InvocationError::Rpc(e) if e.code == 420 => match e.value {
                Some(s) if s <= 10 && ctx.fail_count.get() <= 3 => {
                    ControlFlow::Continue(Duration::from_secs(s as u64 + 1))
                }
                _ => ControlFlow::Break(()),
            },
            InvocationError::Io(_) if ctx.fail_count.get() <= 3 => ControlFlow::Continue(Duration::from_secs(1)),
            _ => ControlFlow::Break(()),
        }
    }
}

/// What the bot's own user says about it: read at startup, again after turning
/// privacy mode off, when an admin sends /ping, and when Telegram says that
/// user changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelfInfo {
    /// Every username `/cmd@name` may name this bot by ([`usernames_of`]).
    pub usernames: Vec<String>,
    /// Privacy mode is on (`bot_chat_history` unset): in a group where the bot
    /// is not an admin, Telegram shows it only commands for it and replies to
    /// it, never a message that starts with a prefix.
    pub privacy_mode: bool,
}

impl SelfInfo {
    /// `None` for `userEmpty`, which says nothing.
    pub fn of(user: &tl::enums::User) -> Option<SelfInfo> {
        match user {
            tl::enums::User::User(u) => Some(SelfInfo {
                usernames: usernames_of(u.username.as_deref(), u.usernames.as_deref().unwrap_or_default()),
                privacy_mode: u.bot && !u.bot_chat_history,
            }),
            tl::enums::User::Empty(_) => None,
        }
    }
}

/// Every username a user goes by: the main one (`username`) and the active ones
/// listed in `usernames` (collectible usernames, and the secondary username a
/// Premium owner may give a bot, Bot API 10.4). With several usernames Telegram
/// lists them all, the main one included, in `usernames` and may leave
/// `username` out (TDLib expects exactly that), so both are read; disabled ones
/// are not.
pub fn usernames_of(main: Option<&str>, listed: &[tl::enums::Username]) -> Vec<String> {
    let active = listed.iter().filter_map(|u| match u {
        tl::enums::Username::Username(u) if u.active => Some(u.username.as_str()),
        tl::enums::Username::Username(_) => None,
    });
    let mut out: Vec<String> = Vec::new();
    for name in main.into_iter().chain(active) {
        if !name.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(name)) {
            out.push(name.to_string());
        }
    }
    out
}

pub struct BotConn {
    pub name: String,
    pub user_id: i64,
    /// The bot's own user as last read.
    me: RwLock<SelfInfo>,
    pub client: Client,
    pub session: Arc<BotSession>,
    pub gates: Gates,
    handle: SenderPoolFatHandle,
}

impl BotConn {
    /// Connect, sign in (if needed) and start receiving updates (with catch-up).
    pub async fn connect(
        db: &Db,
        cfg: &BotConfig,
        api_id: i32,
        api_hash: &str,
        gates: Gates,
    ) -> Result<(Arc<BotConn>, UpdateStream)> {
        let token_user_id = crate::config::Config::bot_id_of(&cfg.token).context("bad token")?;
        reset_session_if_token_changed(db, &cfg.name, token_user_id).await?;

        let session = Arc::new(BotSession::load(db.clone(), &cfg.name)?);
        let params = ConnectionParams {
            retry_policy: Box::new(Policy),
            updates_channel_capacity: NonZeroUsize::new(20_000).unwrap(),
            device_model: "omni".into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            ..Default::default()
        };
        let SenderPool { runner, updates, handle } = SenderPool::with_configuration(session.clone(), api_id, params);
        let client = Client::new(handle.clone());
        let name = cfg.name.clone();
        tokio::spawn(async move {
            runner.run().await;
            info!(bot = %name, "sender pool stopped");
        });

        if !client.is_authorized().await.context("check authorization")? {
            info!(bot = %cfg.name, "signing in with bot token");
            client.bot_sign_in(&cfg.token, api_hash).await.context("bot sign in")?;
        }
        let me = client.get_me().await.context("get_me")?;
        let user_id = me.id().bare_id().unwrap_or(token_user_id);
        if user_id != token_user_id {
            bail!("bot {:?}: session belongs to user {user_id}, token to {token_user_id}", cfg.name);
        }
        let mut me = SelfInfo::of(&me.raw).unwrap_or_default();
        if me.privacy_mode {
            me = turn_privacy_off(&client, &cfg.name).await.unwrap_or(me);
        }
        db.meta_set(&format!("bot:{}:user_id", cfg.name), &user_id.to_string()).await?;
        info!(bot = %cfg.name, user_id, usernames = ?me.usernames, privacy_mode = me.privacy_mode, "connected");

        let stream = client
            .stream_updates(updates, UpdatesConfiguration { catch_up: true })
            .await
            .map_err(|e| anyhow::anyhow!("start update stream: {e}"))?;
        let me = RwLock::new(me);
        let conn = Arc::new(BotConn { name: cfg.name.clone(), user_id, me, client, session, gates, handle });
        Ok((conn, stream))
    }

    pub fn quit(&self) {
        self.handle.quit();
    }

    /// Every username `/cmd@name` may name this bot by.
    pub fn usernames(&self) -> Vec<String> {
        self.me.read().usernames.clone()
    }

    /// Whether privacy mode was on when the bot's own user was last read.
    pub fn privacy_mode(&self) -> bool {
        self.me.read().privacy_mode
    }

    /// Read the bot's own user again and keep what it says, logging what
    /// changed: a username added or switched off, privacy mode switched in
    /// @BotFather while the bot runs.
    pub async fn reread_self(&self) -> Result<SelfInfo, InvocationError> {
        let user = fetch_self(&self.client).await?;
        let Some(new) = SelfInfo::of(&user) else { return Ok(self.me.read().clone()) };
        let old = std::mem::replace(&mut *self.me.write(), new.clone());
        if old.usernames != new.usernames {
            info!(bot = %self.name, usernames = ?new.usernames, "the bot's usernames changed");
        }
        match (old.privacy_mode, new.privacy_mode) {
            (false, true) => {
                warn!(bot = %self.name, "privacy mode is on now: in groups where the bot is not an admin it sees no prefixes; turn it off with /setprivacy in @BotFather")
            }
            (true, false) => {
                info!(bot = %self.name, "privacy mode is off now; this holds for groups the bot joins from now on")
            }
            _ => {}
        }
        Ok(new)
    }

    /// [`Self::reread_self`] in the background, for the update loop (which
    /// never waits on the network): Telegram said the bot's own user changed
    /// (`updateUser`, `updateUserName`). Whether it tells a bot about itself
    /// this way is not verified; an admin's /ping reads the user anyway.
    pub fn reread_self_soon(self: &Arc<Self>) {
        let bot = self.clone();
        tokio::spawn(async move {
            if let Err(e) = bot.reread_self().await {
                warn!(bot = %bot.name, error = %e, "re-reading the bot's own user failed");
            }
        });
    }

    pub async fn invoke<R: tl::RemoteCall>(&self, req: &R) -> Result<R::Return, InvocationError> {
        self.client.invoke(req).await
    }

    /// One attempt, without the library's retries. Message operations handle
    /// FLOOD_WAIT themselves (through the chat gate), so that what they send
    /// after the wait is the newest content rather than a stale request.
    pub async fn invoke_once<R: tl::RemoteCall>(&self, req: &R) -> Result<R::Return, InvocationError> {
        use grammers_tl_types::Deserializable;
        let dc = self.session.home_dc_id().map_err(|_| InvocationError::Dropped("no home datacenter"))?;
        let body = self.handle.raw_invoke_in_dc(dc, req.to_bytes()).await?;
        R::Return::from_bytes(&body).map_err(Into::into)
    }

    /// Resolve a marked chat id to a peer reference, using cached access hashes.
    /// Supergroups/channels not in the cache (e.g. a fresh session that has not
    /// seen an update from them yet) are looked up with `channels.getChannels`,
    /// which bots may call without an access hash for chats they are in.
    async fn peer_ref(&self, chat_id: i64) -> Result<PeerRef> {
        let id = PeerId::from_bot_api_dialog_id(chat_id).with_context(|| format!("invalid chat id {chat_id}"))?;
        if let Some(r) = self.session.peer_ref(id).await.map_err(|e| anyhow::anyhow!("{e}"))? {
            return Ok(r);
        }
        if id.kind() == PeerKind::Channel
            && let Some(bare) = id.bare_id()
        {
            let req = tl::functions::channels::GetChannels {
                id: vec![tl::types::InputChannel { channel_id: bare, access_hash: 0 }.into()],
            };
            match self.invoke(&req).await {
                Ok(res) => {
                    let chats = match res {
                        tl::enums::messages::Chats::Chats(c) => c.chats,
                        tl::enums::messages::Chats::Slice(c) => c.chats,
                    };
                    for ch in chats {
                        let r = PeerRef::from(&ch);
                        if r.id == id {
                            if let Err(e) = self.session.cache_peer(PeerInfo::from(ch)).await {
                                warn!(bot = %self.name, error = %e, "caching resolved channel failed");
                            }
                            info!(bot = %self.name, chat_id, "resolved channel access hash");
                            return Ok(r);
                        }
                    }
                }
                Err(e) => warn!(bot = %self.name, chat_id, error = %e, "resolving channel failed"),
            }
        }
        Ok(id.to_ambient_ref())
    }

    pub async fn input_peer(&self, chat_id: i64) -> Result<tl::enums::InputPeer> {
        Ok((&self.peer_ref(chat_id).await?).into())
    }

    pub async fn input_channel(&self, chat_id: i64) -> Result<tl::enums::InputChannel> {
        Ok((&self.peer_ref(chat_id).await?).into())
    }

    /// Fetch messages by id (works for private chats, groups and supergroups).
    pub async fn get_messages(&self, chat_id: i64, ids: &[i32]) -> Result<Vec<tl::enums::Message>> {
        let id: Vec<tl::enums::InputMessage> =
            ids.iter().map(|&i| tl::types::InputMessageId { id: i }.into()).collect();
        let res = if super::convert::chat_kind(chat_id) == super::convert::ChatKind::Channel {
            let channel = self.input_channel(chat_id).await?;
            self.invoke(&tl::functions::channels::GetMessages { channel, id }).await?
        } else {
            self.invoke(&tl::functions::messages::GetMessages { id }).await?
        };
        let msgs = match res {
            tl::enums::messages::Messages::Messages(m) => m.messages,
            tl::enums::messages::Messages::Slice(m) => m.messages,
            tl::enums::messages::Messages::ChannelMessages(m) => m.messages,
            tl::enums::messages::Messages::NotModified(_) => Vec::new(),
        };
        // Outside supergroups and channels, message ids count across all of the bot's
        // private chats and basic groups: only this chat's messages are its.
        Ok(msgs
            .into_iter()
            .filter(|m| match m {
                tl::enums::Message::Message(m) => super::convert::marked_peer_id(&m.peer_id) == chat_id,
                tl::enums::Message::Service(s) => super::convert::marked_peer_id(&s.peer_id) == chat_id,
                tl::enums::Message::Empty(_) => false,
            })
            .collect())
    }
}

/// The bot's own user (`users.getUsers([inputUserSelf])`), without grammers'
/// `get_me`, which panics on an unexpected answer.
async fn fetch_self(client: &Client) -> Result<tl::enums::User, InvocationError> {
    let mut users = client.invoke(&tl::functions::users::GetUsers { id: vec![tl::enums::InputUser::UserSelf] }).await?;
    users.pop().ok_or(InvocationError::Dropped("users.getUsers returned no user"))
}

/// Privacy mode keeps every prefix in a group from the bot (unless it is an
/// admin there), so the bot turns it off itself with `bots.setBotSettings`
/// (Bot API 10.5), setting nothing else: once per start, never in a loop.
/// Telegram may not accept this layer-234 method on our layer-233 connection
/// (not verified yet); then the warning stays, in the log and in an admin's
/// /ping, and @BotFather is the way. Returns what the bot's own user says
/// afterwards, when that could be read.
async fn turn_privacy_off(client: &Client, bot: &str) -> Option<SelfInfo> {
    warn!(
        bot,
        "privacy mode is on: in groups where the bot is not an admin it sees only commands and replies to it, never a prefix; turning it off"
    );
    let answer = client.invoke(&SetBotSettings { chat_history: Some(true), ..Default::default() }).await;
    if let Err(e) = &answer {
        warn!(bot, error = %e, "bots.setBotSettings failed");
    }
    // What Telegram says now, whatever the answer was: one that could not be
    // read (or never came) may still have changed the setting.
    let after = match (fetch_self(client).await, &answer) {
        (Ok(user), _) => SelfInfo::of(&user),
        (Err(e), Ok(user)) => {
            warn!(bot, error = %e, "re-reading the bot's own user failed; going by the answer of bots.setBotSettings");
            SelfInfo::of(user)
        }
        (Err(e), Err(_)) => {
            warn!(bot, error = %e, "re-reading the bot's own user failed: privacy mode is probably still on; turn it off with /setprivacy in @BotFather");
            None
        }
    }?;
    if after.privacy_mode {
        warn!(bot, "privacy mode is still on: turn it off with /setprivacy in @BotFather");
    } else {
        info!(
            bot,
            "turned privacy mode off; this holds for groups the bot joins from now on: where it already is, remove and re-add it (or make it an admin) for it to see prefixes"
        );
    }
    Some(after)
}

async fn reset_session_if_token_changed(db: &Db, bot: &str, token_user_id: i64) -> Result<()> {
    let key = format!("bot:{bot}:user_id");
    let Some(prev) = db.meta_get(&key).await? else { return Ok(()) };
    if prev.parse::<i64>().ok() == Some(token_user_id) {
        return Ok(());
    }
    warn!(bot, prev = %prev, new = token_user_id, "bot token now belongs to a different bot; resetting its Telegram session");
    let bot = bot.to_string();
    db.call(move |c| {
        let tx = c.transaction()?;
        for t in ["tg_session", "tg_dc", "tg_peer", "tg_update_state", "tg_channel_state"] {
            tx.execute(&format!("DELETE FROM {t} WHERE bot = ?1"), params![bot])?;
        }
        tx.execute("DELETE FROM meta WHERE key = ?1", params![format!("bot:{bot}:user_id")])?;
        tx.commit()?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(username: &str, active: bool, editable: bool) -> tl::enums::Username {
        tl::types::Username { editable, active, deletable: false, expired: false, username: username.into() }.into()
    }

    /// A bot's own user as `users.getUsers` returns it, with what these tests vary.
    fn bot_user(
        username: Option<&str>,
        usernames: Option<Vec<tl::enums::Username>>,
        chat_history: bool,
    ) -> tl::enums::User {
        tl::types::User {
            is_self: true,
            contact: false,
            mutual_contact: false,
            deleted: false,
            bot: true,
            bot_chat_history: chat_history,
            bot_nochats: false,
            verified: false,
            restricted: false,
            min: false,
            bot_inline_geo: false,
            support: false,
            scam: false,
            apply_min_photo: false,
            fake: false,
            bot_attach_menu: false,
            premium: false,
            attach_menu_enabled: false,
            bot_can_edit: false,
            close_friend: false,
            stories_hidden: false,
            stories_unavailable: false,
            contact_require_premium: false,
            bot_business: false,
            bot_has_main_app: false,
            bot_forum_view: false,
            bot_forum_can_manage_topics: false,
            bot_can_manage_bots: false,
            bot_guestchat: false,
            bot_guard: false,
            bot_forum_sidebar: false,
            id: 42,
            access_hash: Some(1),
            first_name: Some("Omni".into()),
            last_name: None,
            username: username.map(str::to_string),
            phone: None,
            photo: None,
            status: None,
            bot_info_version: Some(1),
            restriction_reason: None,
            bot_inline_placeholder: None,
            lang_code: None,
            emoji_status: None,
            usernames,
            stories_max_id: None,
            color: None,
            profile_color: None,
            bot_active_users: None,
            bot_verification_icon: None,
            send_paid_messages_stars: None,
            linked_community_id: None,
        }
        .into()
    }

    #[test]
    fn usernames_main_and_active_extra_ones() {
        // Only the main username.
        assert_eq!(usernames_of(Some("OmniBot"), &[]), ["OmniBot"]);
        // Several: all of them listed, the main one (editable) included, `username` left out;
        // a username switched off does not count.
        let listed = [
            name("OmniBot", true, true),
            name("omni_agent", true, false),
            name("omni", false, false),
            name("o_ai", true, false),
        ];
        assert_eq!(usernames_of(None, &listed), ["OmniBot", "omni_agent", "o_ai"]);
        // Both given: each name once, whatever its case.
        assert_eq!(usernames_of(Some("omnibot"), &listed), ["omnibot", "omni_agent", "o_ai"]);
        assert_eq!(usernames_of(None, &[]), Vec::<String>::new());
        assert_eq!(usernames_of(Some(""), &[]), Vec::<String>::new());
    }

    #[test]
    fn self_info_of_the_bots_user() {
        // Privacy mode is on when the bot may not read the chat history.
        let on = SelfInfo::of(&bot_user(Some("OmniBot"), None, false)).unwrap();
        assert_eq!(on, SelfInfo { usernames: vec!["OmniBot".into()], privacy_mode: true });
        let off =
            SelfInfo::of(&bot_user(None, Some(vec![name("OmniBot", true, true), name("omni_ai", true, false)]), true));
        assert_eq!(off, Some(SelfInfo { usernames: vec!["OmniBot".into(), "omni_ai".into()], privacy_mode: false }));
        assert_eq!(SelfInfo::of(&tl::types::UserEmpty { id: 42 }.into()), None);
    }
}
