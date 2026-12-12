//! TL requests from layers newer than the one grammers 0.12 was generated
//! from (233), written by hand from Telegram's schema: grammers' `RemoteCall`
//! and `Serializable` traits are public, and the connection carries any bytes.
//! Each type keeps the field names and types grammers would generate, so that
//! after upgrading grammers to a layer that has the method the generated
//! `tl::functions::…` type replaces it unchanged.

use grammers_tl_types::{self as tl, Identifiable, Serializable};

/// `bots.setBotSettings` (Bot API 10.5 `setMySettings`, 2026-11-22): a bot
/// changes its own settings, privacy mode included, which used to need
/// @BotFather. Settings left out stay as they are; a bot leaves out `bot` to
/// change itself (as TDLib does). The definition, from TDLib's layer-234
/// schema (commit 5d2c992; Telegram Desktop has it from layer 235, grammers'
/// unreleased 234 does not):
///
/// ```tl
/// bots.setBotSettings#7cc0c0ca flags:# bot:flags.0?InputUser inline_mode:flags.1?Bool inline_placeholder:flags.2?string inline_geo:flags.3?Bool inline_feedback:flags.4?int nochats:flags.5?Bool chat_history:flags.6?Bool business:flags.7?Bool can_manage_bots:flags.8?Bool guestchat:flags.9?Bool guard:flags.10?Bool forum_view:flags.11?Bool forum_can_manage_topics:flags.12?Bool forum_sidebar:flags.13?Bool bot_to_bot_communication_mode:flags.14?Bool callback_mode:flags.15?string = User;
/// ```
///
/// The Bot API names, as the Bot API server and TDLib map them: `inline_mode` =
/// `supports_inline_queries`, `inline_placeholder` = `inline_query_placeholder`,
/// `inline_geo` = `needs_inline_query_location`, `inline_feedback` =
/// `inline_feedback_share_denominator` (passed through as is),
/// `nochats` = NOT `can_join_groups`, `chat_history` = `can_read_all_group_messages`
/// (privacy mode off), `business` = `can_connect_to_business`, `guestchat` =
/// `supports_guest_queries`, `guard` = `supports_join_request_queries`,
/// `forum_view` = `has_topics_enabled`, `forum_can_manage_topics` =
/// `allows_users_to_create_topics`, `forum_sidebar` = `has_topic_sidebar`,
/// `bot_to_bot_communication_mode` = `can_communicate_with_bots`,
/// `callback_mode` = `callback_query_mode` (`""` default, `"auto"`, `"inline"`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SetBotSettings {
    pub bot: Option<tl::enums::InputUser>,
    pub inline_mode: Option<bool>,
    pub inline_placeholder: Option<String>,
    pub inline_geo: Option<bool>,
    pub inline_feedback: Option<i32>,
    pub nochats: Option<bool>,
    pub chat_history: Option<bool>,
    pub business: Option<bool>,
    pub can_manage_bots: Option<bool>,
    pub guestchat: Option<bool>,
    pub guard: Option<bool>,
    pub forum_view: Option<bool>,
    pub forum_can_manage_topics: Option<bool>,
    pub forum_sidebar: Option<bool>,
    pub bot_to_bot_communication_mode: Option<bool>,
    pub callback_mode: Option<String>,
}

impl Identifiable for SetBotSettings {
    const CONSTRUCTOR_ID: u32 = 0x7cc0_c0ca;
}

impl Serializable for SetBotSettings {
    fn serialize(&self, sink: &mut impl FnMut(&[u8])) {
        fn put<T: Serializable>(x: &Option<T>, sink: &mut impl FnMut(&[u8])) {
            if let Some(x) = x {
                x.serialize(sink);
            }
        }
        // Bit n of `flags` says whether the field of `flags.n` is present.
        let present = [
            self.bot.is_some(),
            self.inline_mode.is_some(),
            self.inline_placeholder.is_some(),
            self.inline_geo.is_some(),
            self.inline_feedback.is_some(),
            self.nochats.is_some(),
            self.chat_history.is_some(),
            self.business.is_some(),
            self.can_manage_bots.is_some(),
            self.guestchat.is_some(),
            self.guard.is_some(),
            self.forum_view.is_some(),
            self.forum_can_manage_topics.is_some(),
            self.forum_sidebar.is_some(),
            self.bot_to_bot_communication_mode.is_some(),
            self.callback_mode.is_some(),
        ];
        let flags = present.iter().enumerate().fold(0u32, |f, (n, &p)| if p { f | 1 << n } else { f });
        Self::CONSTRUCTOR_ID.serialize(sink);
        flags.serialize(sink);
        put(&self.bot, sink);
        put(&self.inline_mode, sink);
        put(&self.inline_placeholder, sink);
        put(&self.inline_geo, sink);
        put(&self.inline_feedback, sink);
        put(&self.nochats, sink);
        put(&self.chat_history, sink);
        put(&self.business, sink);
        put(&self.can_manage_bots, sink);
        put(&self.guestchat, sink);
        put(&self.guard, sink);
        put(&self.forum_view, sink);
        put(&self.forum_can_manage_topics, sink);
        put(&self.forum_sidebar, sink);
        put(&self.bot_to_bot_communication_mode, sink);
        put(&self.callback_mode, sink);
    }
}

impl tl::RemoteCall for SetBotSettings {
    type Return = tl::enums::User;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A constructor id is the CRC-32 of its definition without the id.
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in bytes {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    #[test]
    fn constructor_id_is_that_of_the_definition() {
        let def = "bots.setBotSettings flags:# bot:flags.0?InputUser inline_mode:flags.1?Bool \
                   inline_placeholder:flags.2?string inline_geo:flags.3?Bool inline_feedback:flags.4?int \
                   nochats:flags.5?Bool chat_history:flags.6?Bool business:flags.7?Bool \
                   can_manage_bots:flags.8?Bool guestchat:flags.9?Bool guard:flags.10?Bool \
                   forum_view:flags.11?Bool forum_can_manage_topics:flags.12?Bool forum_sidebar:flags.13?Bool \
                   bot_to_bot_communication_mode:flags.14?Bool callback_mode:flags.15?string = User";
        assert_eq!(crc32(def.as_bytes()), SetBotSettings::CONSTRUCTOR_ID);
    }

    /// What the bot sends at startup: only `chat_history` (flag 6) = `boolTrue`.
    #[test]
    fn privacy_mode_off_bytes() {
        let req = SetBotSettings { chat_history: Some(true), ..Default::default() };
        assert_eq!(
            req.to_bytes(),
            [
                0xca, 0xc0, 0xc0, 0x7c, // bots.setBotSettings#7cc0c0ca
                0x40, 0x00, 0x00, 0x00, // flags: 1 << 6
                0xb5, 0x75, 0x72, 0x99, // boolTrue#997275b5
            ]
        );
    }

    /// Fields go in the definition's order, each only with its flag.
    #[test]
    fn fields_in_order_with_their_flags() {
        let req = SetBotSettings {
            bot: Some(tl::enums::InputUser::UserSelf),
            inline_placeholder: Some("hi".into()),
            inline_feedback: Some(10),
            nochats: Some(false),
            callback_mode: Some("auto".into()),
            ..Default::default()
        };
        assert_eq!(
            req.to_bytes(),
            [
                0xca, 0xc0, 0xc0, 0x7c, // bots.setBotSettings#7cc0c0ca
                0x35, 0x80, 0x00, 0x00, // flags: bits 0, 2, 4, 5, 15
                0x3f, 0xb1, 0xc1, 0xf7, // bot: inputUserSelf#f7c1b13f
                0x02, b'h', b'i', 0x00, // inline_placeholder: "hi", padded to 4 bytes
                0x0a, 0x00, 0x00, 0x00, // inline_feedback: 10
                0x37, 0x97, 0x79, 0xbc, // nochats: boolFalse#bc799737
                0x04, b'a', b'u', b't', b'o', 0x00, 0x00, 0x00, // callback_mode: "auto"
            ]
        );
    }

    #[test]
    fn nothing_set_is_just_the_flags() {
        assert_eq!(SetBotSettings::default().to_bytes(), [0xca, 0xc0, 0xc0, 0x7c, 0, 0, 0, 0]);
    }
}
