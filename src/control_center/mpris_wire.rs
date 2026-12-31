// SPDX-License-Identifier: GPL-3.0-only
//! Current-player MPRIS wire from pinned compositor 3b2dad0c
//! src/shell/menubar/mpris.rs. The existing shared session owner registry
//! supplies the actual selected player, verified unique name, and connection.
//! This is not a second player-manager, bus connection, media process,
//! art loader or source of arbitrary player-name/method authority.
use super::{
    interaction::{ControlCenter, ReviewedMedia},
    observations::{
        BookError, Domain, ObservationBook, OwnerPin, ReadLease, ReadTicket, Update, WriteTarget,
    },
    projection::MediaAction,
    state::{MAX_TEXT_BYTES, MediaState},
    wire_client::{Submission, SubmitError},
    write_lease::WriteLease,
};
use std::{collections::HashMap, future::Future};
use zbus::{
    Connection, Message,
    message::Type,
    names::{OwnedUniqueName, OwnedWellKnownName},
    zvariant::{OwnedValue, Value},
};

pub const PREFIX: &str = "org.mpris.MediaPlayer2.";
pub const PATH: &str = "/org/mpris/MediaPlayer2";
pub const ROOT: &str = "org.mpris.MediaPlayer2";
pub const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
pub const CHANGED: &str = "PropertiesChanged";
const MAX_REPLY_BYTES: usize = 64 * 1024;
const MAX_PROPERTIES: usize = 128;
const MAX_METADATA: usize = 64;
const MAX_ARTISTS: usize = 32;
pub const READ_DEADLINE_MS: u64 = 25_000;
type Properties = HashMap<String, OwnedValue>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    Malformed,
    Transport,
    Deadline,
    Revoked,
}
#[derive(Clone, Debug, PartialEq)]
pub enum ReadStatus {
    Decoded(MediaState),
    Unknown(ReadFailure),
}
pub struct PlayerRead(ReadLease);
pub struct PlayerReadResult {
    ticket: ReadTicket,
    status: ReadStatus,
}
impl PlayerReadResult {
    /// This decoded reply is not current until finish accepts the exact
    /// ticket. Render from book.snapshot(), never this detached receipt.
    pub fn status(&self) -> &ReadStatus {
        &self.status
    }
    pub fn finish(self, book: &mut ObservationBook) -> Result<bool, BookError> {
        book.finish_read(
            self.ticket,
            match self.status {
                ReadStatus::Decoded(m) => Update::Media(m),
                ReadStatus::Unknown(_) => Update::Unavailable(Domain::Media),
            },
        )
    }
}
fn bounded(s: String) -> Option<String> {
    (s.len() <= MAX_TEXT_BYTES && !s.contains('\0')).then_some(s)
}
fn optional_string(properties: &mut Properties, key: &str) -> Option<String> {
    match properties.remove(key) {
        Some(v) => String::try_from(v).ok().and_then(bounded),
        None => Some(String::new()),
    }
}
fn flag(properties: &mut Properties, key: &str) -> Option<bool> {
    // Source absent capability means an inert control, never inferred true.
    match properties.remove(key) {
        Some(v) => bool::try_from(v).ok(),
        None => Some(false),
    }
}
fn artists(value: OwnedValue) -> Option<String> {
    match &*value {
        Value::Array(a) if a.len() <= MAX_ARTISTS => {
            let names = Vec::<String>::try_from(value).ok()?;
            let mut total = 0usize;
            for (i, n) in names.iter().enumerate() {
                if n.contains('\0') {
                    return None;
                }
                total = total
                    .checked_add(n.len())?
                    .checked_add(if i == 0 { 0 } else { 2 })?;
                if total > MAX_TEXT_BYTES {
                    return None;
                }
            }
            Some(names.join(", "))
        }
        Value::Str(_) => String::try_from(value).ok().and_then(bounded),
        _ => None,
    }
}
fn decode_properties(message: &Message) -> Option<Properties> {
    let body = message.body();
    // Limit the already-received bytes before allocating a property map.
    // No claim of transport preallocation or duplicate dictionary proof.
    if body.len() > MAX_REPLY_BYTES {
        return None;
    }
    let p: Properties = body.deserialize().ok()?;
    (p.len() <= MAX_PROPERTIES).then_some(p)
}
fn parse(mut root: Properties, mut player: Properties) -> Option<MediaState> {
    if root.len() > MAX_PROPERTIES || player.len() > MAX_PROPERTIES {
        return None;
    }
    let identity = String::try_from(root.remove("Identity")?)
        .ok()
        .and_then(bounded)?;
    let status = String::try_from(player.remove("PlaybackStatus")?).ok()?;
    let playing = match status.as_str() {
        "Playing" => true,
        "Paused" | "Stopped" => false,
        _ => return None,
    };
    let mut metadata: Properties = match player.remove("Metadata") {
        Some(v) => v.try_into().ok()?,
        None => Properties::new(),
    };
    if metadata.len() > MAX_METADATA {
        return None;
    }
    let title = optional_string(&mut metadata, "xesam:title")?;
    let artist = match metadata.remove("xesam:artist") {
        Some(v) => artists(v)?,
        None => String::new(),
    };
    // Opaque MPRIS metadata only: there is no URL/path dereference here.
    let art_url = optional_string(&mut metadata, "mpris:artUrl")?;
    Some(MediaState {
        has_player: true,
        playing,
        title,
        identity,
        artist,
        art_url,
        can_control: flag(&mut player, "CanControl")?,
        can_go_previous: flag(&mut player, "CanGoPrevious")?,
        can_go_next: flag(&mut player, "CanGoNext")?,
        can_play: flag(&mut player, "CanPlay")?,
        can_pause: flag(&mut player, "CanPause")?,
    })
}
fn method(action: MediaAction) -> &'static str {
    match action {
        MediaAction::Previous => "Previous",
        MediaAction::Play => "Play",
        MediaAction::Pause => "Pause",
        MediaAction::Next => "Next",
    }
}
/// The trusted shared registry establishes the CURRENT selected MPRIS
/// player's actual well-known name/unique owner on this exact session bus.
/// Local domain pin merely scopes revisions, not identity authentication.
pub struct CurrentPlayerBinding<'a> {
    connection: &'a Connection,
    owner: OwnerPin,
    service: OwnedWellKnownName,
    destination: OwnedUniqueName,
}
impl<'a> CurrentPlayerBinding<'a> {
    pub fn from_verified_current(
        connection: &'a Connection,
        book: &ObservationBook,
        owner: OwnerPin,
        service: &str,
        destination: &str,
    ) -> Result<Self, SubmitError> {
        if owner.domain() != Domain::Media
            || !service.starts_with(PREFIX)
            || service.len() <= PREFIX.len()
            || service.len() > 255
            || !destination.starts_with(':')
            || destination.len() > 255
        {
            return Err(SubmitError::BindingMismatch);
        }
        if !book.owner_is_current(owner) {
            return Err(SubmitError::Stale);
        }
        if connection.is_closed() {
            return Err(SubmitError::Closed);
        }
        let service = OwnedWellKnownName::try_from(service.to_owned())
            .map_err(|_| SubmitError::BindingMismatch)?;
        let destination = OwnedUniqueName::try_from(destination.to_owned())
            .map_err(|_| SubmitError::BindingMismatch)?;
        Ok(Self {
            connection,
            owner,
            service,
            destination,
        })
    }
    pub fn service(&self) -> &str {
        self.service.as_str()
    }
    /// Source listens to PropertiesChanged on ROOT and PLAYER. A valid new
    /// signal invalidates the old whole observation and requests both maps
    /// again instead of merging partial values into a stale owner snapshot.
    /// An authenticated malformed signal also fails closed/requeries.
    pub fn properties_changed(
        &self,
        book: &mut ObservationBook,
        message: &Message,
    ) -> Result<Option<ReadTicket>, BookError> {
        let h = message.header();
        if !book.owner_is_current(self.owner)
            || h.message_type() != Type::Signal
            || h.sender()
                .is_none_or(|s| s.as_str() != self.destination.as_str())
            || h.path().is_none_or(|p| p.as_str() != PATH)
            || h.interface().is_none_or(|i| i.as_str() != PROPERTIES)
            || h.member().is_none_or(|m| m.as_str() != CHANGED)
        {
            return Ok(None);
        }
        let body = message.body();
        if body.len() <= MAX_REPLY_BYTES
            && let Ok((interface, _, _)) = body.deserialize::<(String, Properties, Vec<String>)>()
            && interface != ROOT
            && interface != PLAYER
        {
            return Ok(None);
        }
        if !book.signal(self.owner, Update::Unavailable(Domain::Media))? {
            return Ok(None);
        }
        book.begin_read(self.owner)
    }
    pub fn prepare_read(
        &self,
        book: &mut ObservationBook,
        ticket: ReadTicket,
    ) -> Result<PlayerRead, SubmitError> {
        if ticket.owner() != self.owner {
            return Err(SubmitError::BindingMismatch);
        }
        let lease = book
            .start_transport_read(ticket)
            .ok_or(SubmitError::Stale)?;
        Ok(PlayerRead(lease))
    }
    pub async fn read_player(
        &self,
        read: PlayerRead,
        deadline: impl Future<Output = ()>,
    ) -> Result<PlayerReadResult, SubmitError> {
        let lease = read.0;
        let ticket = lease.ticket();
        if ticket.owner() != self.owner {
            return Err(SubmitError::BindingMismatch);
        }
        let status = if !lease.is_current() {
            ReadStatus::Unknown(ReadFailure::Revoked)
        } else if self.connection.is_closed() {
            ReadStatus::Unknown(ReadFailure::Transport)
        } else {
            futures_lite::future::or(
                async {
                    lease.revoked().await;
                    ReadStatus::Unknown(ReadFailure::Revoked)
                },
                futures_lite::future::or(
                    async {
                        deadline.await;
                        ReadStatus::Unknown(ReadFailure::Deadline)
                    },
                    async {
                        match self.read_maps(&lease).await {
                            Ok((root, player)) => parse(root, player)
                                .map(ReadStatus::Decoded)
                                .unwrap_or(ReadStatus::Unknown(ReadFailure::Malformed)),
                            Err(e) => ReadStatus::Unknown(e),
                        }
                    },
                ),
            )
            .await
        };
        let status = if lease.is_current() {
            status
        } else {
            ReadStatus::Unknown(ReadFailure::Revoked)
        };
        Ok(PlayerReadResult { ticket, status })
    }
    async fn read_maps(&self, lease: &ReadLease) -> Result<(Properties, Properties), ReadFailure> {
        async fn query(
            binding: &CurrentPlayerBinding<'_>,
            interface: &str,
        ) -> Result<Properties, ReadFailure> {
            let reply = binding
                .connection
                .call_method(
                    Some(binding.destination.as_str()),
                    PATH,
                    Some(PROPERTIES),
                    "GetAll",
                    &(interface,),
                )
                .await
                .map_err(|_| ReadFailure::Transport)?;
            decode_properties(&reply).ok_or(ReadFailure::Malformed)
        }
        // Both belong to the same exact owner/read ticket. A replacement or
        // newer signal invalidates the eventual combined receipt.
        let root = query(self, ROOT).await?;
        if !lease.is_current() {
            return Err(ReadFailure::Revoked);
        }
        let player = query(self, PLAYER).await?;
        Ok((root, player))
    }
    pub fn prepare_submit<'binding>(
        &'binding self,
        controller: &mut ControlCenter,
        book: &mut ObservationBook,
        review: ReviewedMedia,
    ) -> Result<PreparedMedia<'binding, 'a>, SubmitError> {
        let Some(action) = review.consume(controller, book, self.owner) else {
            return Err(SubmitError::Stale);
        };
        if self.connection.is_closed() {
            return Err(SubmitError::Closed);
        }
        let lease = WriteLease::acquire(controller, book, self.owner, WriteTarget::Media)
            .ok_or(SubmitError::Stale)?;
        Ok(PreparedMedia {
            binding: self,
            lease,
            action,
        })
    }
}
/// Nonclone submission tied to original connection and unique service owner.
pub struct PreparedMedia<'binding, 'connection> {
    binding: &'binding CurrentPlayerBinding<'connection>,
    lease: WriteLease,
    action: MediaAction,
}
impl PreparedMedia<'_, '_> {
    pub async fn submit(
        self,
        deadline: impl Future<Output = ()>,
    ) -> Result<Submission, SubmitError> {
        self.lease
            .run(deadline, async {
                if self.binding.connection.is_closed() {
                    return Err(SubmitError::Closed);
                }
                let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(self.binding.connection)
                    .destination(self.binding.destination.as_str())
                    .map_err(|_| SubmitError::BindingMismatch)?
                    .path(PATH)
                    .map_err(|_| SubmitError::BindingMismatch)?
                    .interface(PLAYER)
                    .map_err(|_| SubmitError::BindingMismatch)?
                    .cache_properties(zbus::proxy::CacheProperties::No)
                    .build()
                    .await
                    .map_err(|_| SubmitError::UnconfirmedTransport)?;
                self.lease.before_send()?;
                proxy
                    .call_noreply(method(self.action), &())
                    .await
                    .map_err(|_| SubmitError::UnconfirmedTransport)?;
                Ok(Submission::SentNoReply)
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::super::{interaction::FramePin, observations::SessionPin, projection::ModulesStyle};
    use super::*;
    use zbus::message::Flags;
    fn str_value(s: &str) -> OwnedValue {
        OwnedValue::try_from(Value::from(s)).unwrap()
    }
    fn fake_metadata() -> Properties {
        HashMap::from([
            ("xesam:title".into(), str_value("Synthetic song")),
            (
                "xesam:artist".into(),
                OwnedValue::try_from(Value::from(vec!["A", "B"])).unwrap(),
            ),
            ("mpris:artUrl".into(), str_value("file:///never/open.png")),
        ])
    }
    fn properties() -> (Properties, Properties) {
        (
            HashMap::from([("Identity".into(), str_value("Fixture player"))]),
            HashMap::from([
                ("PlaybackStatus".into(), str_value("Paused")),
                ("Metadata".into(), OwnedValue::from(fake_metadata())),
                ("CanControl".into(), OwnedValue::from(true)),
                ("CanPlay".into(), OwnedValue::from(true)),
                ("CanPause".into(), OwnedValue::from(true)),
                ("CanGoPrevious".into(), OwnedValue::from(true)),
                ("CanGoNext".into(), OwnedValue::from(true)),
            ]),
        )
    }
    fn observed() -> (ObservationBook, SessionPin, OwnerPin) {
        let mut b = ObservationBook::default();
        let session = b.begin_session().unwrap();
        let owner = b.bind_owner(session, Domain::Media).unwrap().unwrap();
        (b, session, owner)
    }
    fn shown(book: &ObservationBook) -> ControlCenter {
        let mut c = ControlCenter::default();
        c.sync_observations(book, 0).unwrap();
        c.open_main(ModulesStyle::Grouped).unwrap();
        c
    }
    fn frame(c: &ControlCenter) -> FramePin {
        c.frame().unwrap().unwrap().pin
    }
    #[test]
    fn exact_source_metadata_capabilities_and_bounded_reply() {
        let (root, player) = properties();
        let state = parse(root, player).unwrap();
        assert!(state.has_player);
        assert!(!state.playing);
        assert_eq!(state.title, "Synthetic song");
        assert_eq!(state.artist, "A, B");
        assert_eq!(state.art_url, "file:///never/open.png");
        // Source fallback artist string is accepted as display metadata,
        // but a malformed or oversized vector never gets joined/cloned.
        assert_eq!(artists(str_value("Single")).unwrap(), "Single");
        assert!(
            artists(OwnedValue::try_from(Value::from(vec!["x"; MAX_ARTISTS + 1])).unwrap())
                .is_none()
        );
        let (root, mut player) = properties();
        player.insert("PlaybackStatus".into(), str_value("not source status"));
        assert!(parse(root, player).is_none());
        let (root, mut player) = properties();
        player.remove("CanGoNext");
        assert!(!parse(root, player).unwrap().can_go_next);
        let (root, mut player) = properties();
        player.insert("CanControl".into(), str_value("true"));
        assert!(parse(root, player).is_none());
        let (mut large, _) = properties();
        large.insert(
            "unknown".into(),
            OwnedValue::try_from(Value::from("x".repeat(MAX_REPLY_BYTES))).unwrap(),
        );
        let message = Message::signal(PATH, PROPERTIES, CHANGED)
            .unwrap()
            .build(&large)
            .unwrap();
        assert!(message.body().len() > MAX_REPLY_BYTES);
        assert!(decode_properties(&message).is_none());
        let wrong = Message::signal(PATH, PROPERTIES, CHANGED)
            .unwrap()
            .build(&(false,))
            .unwrap();
        assert!(decode_properties(&wrong).is_none());
        for (action, member) in [
            (MediaAction::Play, "Play"),
            (MediaAction::Pause, "Pause"),
            (MediaAction::Previous, "Previous"),
            (MediaAction::Next, "Next"),
        ] {
            let msg = Message::method_call(PATH, method(action))
                .unwrap()
                .destination(":1.70")
                .unwrap()
                .interface(PLAYER)
                .unwrap()
                .with_flags(Flags::NoReplyExpected)
                .unwrap()
                .build(&())
                .unwrap();
            assert_eq!(msg.header().member().unwrap().as_str(), member);
            assert_eq!(msg.header().interface().unwrap().as_str(), PLAYER);
            assert!(
                msg.header()
                    .primary()
                    .flags()
                    .contains(Flags::NoReplyExpected)
            );
            assert!(
                !msg.header()
                    .primary()
                    .flags()
                    .contains(Flags::AllowInteractiveAuth)
            );
            assert!(msg.body().is_empty());
        }
    }
    #[test]
    fn current_capability_owner_and_read_revision_pin_media_actions() {
        let (mut b, s, owner) = observed();
        let (root, player) = properties();
        let state = parse(root, player).unwrap();
        b.signal(owner, Update::Media(state.clone())).unwrap();
        let mut c = shown(&b);
        let old = frame(&c);
        assert!(
            c.review_media(&b, owner, old, MediaAction::Pause, 0)
                .unwrap()
                .is_none()
        );
        let reviewed = c
            .review_media(&b, owner, old, MediaAction::Play, 0)
            .unwrap()
            .unwrap();
        assert_eq!(reviewed.consume(&c, &b, owner), Some(MediaAction::Play));
        let token = c
            .review_media(&b, owner, frame(&c), MediaAction::Play, 0)
            .unwrap()
            .unwrap();
        let new = b.bind_owner(s, Domain::Media).unwrap().unwrap();
        b.signal(new, Update::Media(state)).unwrap();
        assert!(token.consume(&c, &b, owner).is_none());
        assert!(
            c.review_media(&b, new, frame(&c), MediaAction::Play, 0)
                .unwrap()
                .is_none()
        );
        c.sync_observations(&b, 1).unwrap();
        let pending = b.begin_read(new).unwrap().unwrap();
        c.sync_observations(&b, 1).unwrap();
        assert!(
            c.review_media(&b, new, frame(&c), MediaAction::Play, 1)
                .unwrap()
                .is_none()
        );
        assert!(b.cancel_read(pending).unwrap());
        c.sync_observations(&b, 2).unwrap();
        assert!(
            c.review_media(&b, new, frame(&c), MediaAction::Play, 2)
                .unwrap()
                .is_none()
        );
    }
    #[cfg(feature = "dbus-tests")]
    mod channel {
        use super::*;
        use zbus::{
            Guid,
            connection::{Builder, socket::Channel},
            message::Header,
        };
        struct Root;
        #[zbus::interface(name = "org.mpris.MediaPlayer2")]
        impl Root {
            #[zbus(property, name = "Identity")]
            fn identity(&self) -> &str {
                "Fixture player"
            }
        }
        struct Player(async_channel::Sender<(String, bool, String)>);
        #[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
        impl Player {
            #[zbus(property, name = "PlaybackStatus")]
            fn playback_status(&self) -> &str {
                "Paused"
            }
            #[zbus(property, name = "Metadata")]
            fn metadata(&self) -> Properties {
                fake_metadata()
            }
            #[zbus(property, name = "CanControl")]
            fn can_control(&self) -> bool {
                true
            }
            #[zbus(property, name = "CanPlay")]
            fn can_play(&self) -> bool {
                true
            }
            #[zbus(property, name = "CanPause")]
            fn can_pause(&self) -> bool {
                true
            }
            #[zbus(property, name = "CanGoPrevious")]
            fn can_go_previous(&self) -> bool {
                true
            }
            #[zbus(property, name = "CanGoNext")]
            fn can_go_next(&self) -> bool {
                true
            }
            #[zbus(name = "Play")]
            fn play(&self, #[zbus(header)] h: Header<'_>) {
                self.0
                    .try_send((
                        h.member().unwrap().as_str().into(),
                        h.primary().flags().contains(Flags::NoReplyExpected),
                        h.destination().unwrap().as_str().into(),
                    ))
                    .unwrap();
            }
        }
        #[test]
        #[ignore = "Run isolated: P2P Channel fixture can intermittently stall"]
        fn source_mpris_current_player_two_getall_and_no_reply_play_private_channel() {
            futures_lite::future::block_on(async {
                let (a, b) = Channel::pair();
                let guid = Guid::generate();
                let (tx, rx) = async_channel::bounded(1);
                let server = Builder::authenticated_socket(a, guid.clone())
                    .unwrap()
                    .p2p()
                    .unique_name(":1.70")
                    .unwrap()
                    .serve_at(PATH, Root)
                    .unwrap()
                    .serve_at(PATH, Player(tx))
                    .unwrap()
                    .build()
                    .await
                    .unwrap();
                let client = Builder::authenticated_socket(b, guid)
                    .unwrap()
                    .p2p()
                    .unique_name(":1.71")
                    .unwrap()
                    .build()
                    .await
                    .unwrap();
                assert!(!server.is_closed());
                let (mut book, _, owner) = observed();
                assert!(
                    CurrentPlayerBinding::from_verified_current(
                        &client,
                        &book,
                        owner,
                        "org.mpris.MediaPlayer2",
                        ":1.70"
                    )
                    .is_err()
                );
                let binding = CurrentPlayerBinding::from_verified_current(
                    &client,
                    &book,
                    owner,
                    "org.mpris.MediaPlayer2.fixture",
                    ":1.70",
                )
                .unwrap();
                assert_eq!(binding.service(), "org.mpris.MediaPlayer2.fixture");
                let ticket = book.begin_read(owner).unwrap().unwrap();
                let read = binding.prepare_read(&mut book, ticket).unwrap();
                assert!(binding.prepare_read(&mut book, ticket).is_err());
                let decoded = binding
                    .read_player(read, std::future::pending())
                    .await
                    .unwrap();
                assert!(
                    matches!(decoded.status(),ReadStatus::Decoded(m) if m.title=="Synthetic song" && m.artist=="A, B" && !m.playing)
                );
                assert_eq!(book.snapshot().unwrap().media, None);
                assert!(decoded.finish(&mut book).unwrap());
                let mut c = shown(&book);
                let token = c
                    .review_media(&book, owner, frame(&c), MediaAction::Play, 0)
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    binding
                        .prepare_submit(&mut c, &mut book, token)
                        .unwrap()
                        .submit(std::future::pending())
                        .await,
                    Ok(Submission::SentNoReply)
                );
                assert_eq!(
                    rx.recv().await.unwrap(),
                    ("Play".into(), true, ":1.70".into())
                );
                assert!(!book.snapshot().unwrap().media.as_ref().unwrap().playing);
                let wrong = Message::signal(PATH, PROPERTIES, CHANGED)
                    .unwrap()
                    .sender(":1.99")
                    .unwrap()
                    .build(&(PLAYER, Properties::new(), Vec::<String>::new()))
                    .unwrap();
                assert!(
                    binding
                        .properties_changed(&mut book, &wrong)
                        .unwrap()
                        .is_none()
                );
                let other = Message::signal(PATH, PROPERTIES, CHANGED)
                    .unwrap()
                    .sender(":1.70")
                    .unwrap()
                    .build(&("org.example.Other", Properties::new(), Vec::<String>::new()))
                    .unwrap();
                assert!(
                    binding
                        .properties_changed(&mut book, &other)
                        .unwrap()
                        .is_none()
                );
                let changed = Message::signal(PATH, PROPERTIES, CHANGED)
                    .unwrap()
                    .sender(":1.70")
                    .unwrap()
                    .build(&(
                        PLAYER,
                        HashMap::from([("PlaybackStatus".to_owned(), str_value("Playing"))]),
                        Vec::<String>::new(),
                    ))
                    .unwrap();
                let refresh = binding
                    .properties_changed(&mut book, &changed)
                    .unwrap()
                    .unwrap();
                assert_eq!(book.snapshot().unwrap().media, None);
                let read = binding.prepare_read(&mut book, refresh).unwrap();
                let expired = binding
                    .read_player(read, std::future::ready(()))
                    .await
                    .unwrap();
                assert_eq!(
                    expired.status(),
                    &ReadStatus::Unknown(ReadFailure::Deadline)
                );
                assert!(expired.finish(&mut book).unwrap());
                assert!(rx.try_recv().is_err());
            });
        }
    }
}
