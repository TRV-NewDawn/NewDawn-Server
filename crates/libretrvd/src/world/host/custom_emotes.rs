//! The emotes past the original's ([`protocol::custom_emotes`]), shown to the others.

use super::*;

impl WorldHost {
    /// The client of `session` can play them.
    pub(crate) fn custom_emotes_asked(&mut self, session: SessionId) {
        if let Some(member) = self.members.get_mut(&session) {
            member.asks_custom_emotes = true;
        }
    }

    /// `from`'s player plays the emote `number`: the players in range see it, and those whose client
    /// never asked see the plain dance.
    pub(crate) fn custom_emote(&mut self, from: SessionId, number: i64) {
        let Some(entity) = self.members.get(&from).map(|member| member.entity.0) else {
            return;
        };
        let instance =
            (self.registry.world_of(from)).and_then(|world| self.registry.instance(world));
        let Some((instance, origin)) =
            instance.and_then(|instance| Some((instance, instance.player(from)?.position)))
        else {
            return;
        };
        let radius = instance.config().interest_radius.map(f64::from);
        let near = |at| radius.is_none_or(|radius| origin.distance_squared(at) <= radius * radius);
        let to: Vec<SessionId> = (instance.players())
            .filter(|(session, view)| *session != from && near(view.position))
            .map(|(session, _)| session)
            .collect();
        for to in to {
            let asked = (self.members.get(&to)).is_some_and(|member| member.asks_custom_emotes);
            let shown = if asked { number } else { protocol::PLAIN_DANCE };
            let message = protocol::start_emote(entity, shown);
            self.deliver_frame(to, vec![message], Delivery::Lossy);
        }
    }
}
