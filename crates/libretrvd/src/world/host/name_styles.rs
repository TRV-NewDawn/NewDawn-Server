//! The looks that admins give players' names (`account.name_style_set`). They go only to clients that asked for them
//! ([`protocol::NAME_STYLES_REQUEST`]), since the original one doesn't know the message.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};

use super::*;

/// The key of `profile_meta`'s `extra` that holds a player's [`NameStyle`].
pub(super) const KEY: &str = "name_style";

/// The look of a player's name. Without `markup`, `css` styles the plain name.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct NameStyle {
    /// The name that `markup` was written for.
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) markup: String,
    #[serde(default)]
    pub(crate) css: String,
}

impl NameStyle {
    fn is_plain(&self) -> bool {
        self.markup.is_empty() && self.css.is_empty()
    }

    /// The style of a player who is called `name` now: none when its markup spells another name.
    fn worn_by(self, name: &str) -> Self {
        match self.markup.is_empty() || self.name == name {
            true => self,
            false => Self::default(),
        }
    }
}

/// The looks of every styled name, for the lists that name players away from the reader.
#[derive(Debug, Default)]
pub(crate) struct NamedStyles(Mutex<BTreeMap<String, NameStyle>>);

impl NamedStyles {
    /// The looks the store holds now, by the name each player has now.
    pub(crate) fn read(
        store: &mut Store,
    ) -> Result<BTreeMap<String, NameStyle>, libretrv_store::StoreError> {
        let mut named = BTreeMap::new();
        for (account, kept) in store.profile().extras(KEY)? {
            let known = store.accounts().get(account)?;
            let Some(name) = known.and_then(|account| account.display_name) else {
                continue;
            };
            let style: NameStyle = serde_json::from_value(kept).unwrap_or_default();
            let style = style.worn_by(&name);
            if !style.is_plain() {
                named.insert(name, style);
            }
        }
        Ok(named)
    }

    /// Takes `now` as the looks; the messages that tell what changed, the names gone plain first.
    pub(crate) fn change(&self, now: BTreeMap<String, NameStyle>) -> Vec<RawMessage> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let gone = held.keys().filter(|name| !now.contains_key(*name));
        let gone = gone.map(|name| protocol::named_style(name, "", ""));
        let new = now
            .iter()
            .filter(|(name, style)| held.get(*name) != Some(style));
        let new = new.map(|(name, style)| protocol::named_style(name, &style.markup, &style.css));
        let told = gone.chain(new).collect();
        *held = now;
        told
    }

    fn all(&self) -> Vec<RawMessage> {
        let held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let all = held.iter();
        all.map(|(name, style)| protocol::named_style(name, &style.markup, &style.css))
            .collect()
    }
}

impl WorldHost {
    /// The client of `session` shows looks in its lists: it gets every styled name's now, and what changes later.
    pub(crate) fn named_styles_asked(&mut self, session: SessionId, named: &NamedStyles) {
        let Some(member) = self.members.get_mut(&session) else {
            return;
        };
        member.asks_named_styles = true;
        let all = named.all();
        if !all.is_empty() {
            self.deliver_frame(session, all, Delivery::Reliable);
        }
    }

    /// The client of `session` opens addresses in chat: it gets `told` now ([`protocol::CHAT_LINKS`]), and what changes
    /// later.
    pub(crate) fn chat_links_asked(&mut self, session: SessionId, told: RawMessage) {
        if let Some(member) = self.members.get_mut(&session) {
            member.asks_chat_links = true;
            self.deliver_frame(session, vec![told], Delivery::Reliable);
        }
    }

    /// Tells the client of `account` that an address was refused.
    pub(crate) fn chat_link_refused(&mut self, account: AccountId, toast: RawMessage) {
        if let Some(session) = self.session_of_account(account) {
            self.deliver_frame(session, vec![toast], Delivery::Reliable);
        }
    }

    pub(crate) fn chat_links_changed(&mut self, told: &RawMessage) {
        let mut asked: Vec<SessionId> = (self.members.iter())
            .filter(|(_, member)| member.asks_chat_links)
            .map(|(session, _)| *session)
            .collect();
        asked.sort_unstable();
        for session in asked {
            self.deliver_frame(session, vec![told.clone()], Delivery::Reliable);
        }
    }

    /// Tells `changed` to every client that shows looks in its lists.
    pub(crate) fn named_styles_changed(&mut self, changed: &[RawMessage]) {
        let mut asked: Vec<SessionId> = (self.members.iter())
            .filter(|(_, member)| member.asks_named_styles)
            .map(|(session, _)| *session)
            .collect();
        asked.sort_unstable();
        for session in asked {
            self.deliver_frame(session, changed.to_vec(), Delivery::Reliable);
        }
    }

    /// The style of `account`'s name, as the store keeps it.
    pub(crate) fn stored_name_style(&self, store: &mut Store, account: AccountId) -> NameStyle {
        let kept: NameStyle = self.stored_extra(store, account, KEY);
        let known = store.accounts().get(account).ok().flatten();
        let name = known.and_then(|account| account.display_name);
        kept.worn_by(&name.unwrap_or_default())
    }

    /// Gives the name of `account`'s player `style`, by `actor`: stored, audited, and shown at once. Whether the player
    /// is in a world.
    pub(crate) fn change_name_style(
        &mut self,
        store: &mut Store,
        actor: Actor,
        account: AccountId,
        style: NameStyle,
    ) -> Result<bool, ProgressRefusal> {
        self.store_extra(store, account, KEY, &style)?;
        let note = match style.is_plain() {
            true => "a plain name again",
            false => "a style for the name",
        };
        super::progress::audit_progress(store, actor, "account.name_style_set", account, note);
        Ok(self.wear_name_style(account, style))
    }

    fn wear_name_style(&mut self, account: AccountId, style: NameStyle) -> bool {
        let Some(session) = self.session_of_account(account) else {
            return false;
        };
        if let Some(member) = self.members.get_mut(&session) {
            member.name_style = style;
        }
        self.show_name_style(session);
        self.registry.world_of(session).is_some()
    }

    /// The client of `session` knows of styles: it gets those of its world now, and later ones as they come.
    pub(crate) fn name_styles_asked(&mut self, session: SessionId) {
        let Some(member) = self.members.get_mut(&session) else {
            return;
        };
        if std::mem::replace(&mut member.asks_name_styles, true) {
            return;
        }
        let Some(world) = self.registry.world_of(session) else {
            return;
        };
        for other in self.sessions_in(world) {
            self.send_name_style(session, other);
        }
    }

    /// The feature was switched: every style comes or goes.
    pub(crate) fn name_styles_switched(&mut self) {
        let mut styled: Vec<SessionId> = (self.members.iter())
            .filter(|(_, member)| !member.name_style.is_plain())
            .map(|(session, _)| *session)
            .collect();
        styled.sort_unstable();
        for session in styled {
            self.show_name_style(session);
        }
    }

    /// Tells the world of `session`'s player, itself too, how its name looks now.
    fn show_name_style(&mut self, session: SessionId) {
        let Some(world) = self.registry.world_of(session) else {
            return;
        };
        let Some(message) = self.name_style_message(session) else {
            return;
        };
        for to in self.sessions_in(world) {
            if self.members.get(&to).is_some_and(|m| m.asks_name_styles) {
                self.deliver_frame(to, vec![message.clone()], Delivery::Reliable);
            }
        }
    }

    /// Tells `to` the style of the name of `of`'s player, when it asked and there is one.
    pub(super) fn send_name_style(&mut self, to: SessionId, of: SessionId) {
        let asked = self.members.get(&to).is_some_and(|m| m.asks_name_styles);
        let styled = |member: &Member| !member.name_style.is_plain();
        if !asked || !self.name_styles_on() || !self.members.get(&of).is_some_and(styled) {
            return;
        }
        if let Some(message) = self.name_style_message(of) {
            self.deliver_frame(to, vec![message], Delivery::Reliable);
        }
    }

    fn name_styles_on(&self) -> bool {
        (self.registry.content().name_styles_on).load(Ordering::Relaxed)
    }

    /// A plain name while the feature is off.
    fn name_style_message(&self, session: SessionId) -> Option<RawMessage> {
        let member = self.members.get(&session)?;
        let (markup, css) = match self.name_styles_on() {
            true => (&*member.name_style.markup, &*member.name_style.css),
            false => ("", ""),
        };
        Some(protocol::name_style(member.entity.0, markup, css))
    }
}
