//! What the daemon knows of the linked Discord account: servers, channels,
//! DMs, friends, presences, voice states and read states. The gateway fills
//! it from READY and its events; the app reads it through the IPC lines built
//! here.

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, OnceLock},
};

use serde_json::Value;

pub const VIEW_CHANNEL: u64 = 1 << 10;
pub const ADMINISTRATOR: u64 = 1 << 3;
pub const ALL: u64 = u64::MAX;

#[derive(Debug, Clone, Default)]
pub struct User {
    pub id: String,
    pub username: String,
    pub global_name: Option<String>,
    pub avatar: Option<String>,
}

impl User {
    pub fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            username: value["username"].as_str().unwrap_or_default().to_owned(),
            global_name: value["global_name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            avatar: value["avatar"].as_str().map(str::to_owned),
        })
    }

    pub fn display(&self) -> &str {
        self.global_name.as_deref().unwrap_or(&self.username)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Overwrite {
    pub id: String,
    pub member: bool,
    pub allow: u64,
    pub deny: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub kind: i64,
    pub parent: String,
    pub position: i64,
    pub topic: String,
    pub last_message: u64,
    pub overwrites: Vec<Overwrite>,
}

/// A mute: whether it is set, and when it ends in Unix milliseconds (none:
/// until unmuted).
#[derive(Debug, Clone, Copy, Default)]
pub struct Mute {
    pub muted: bool,
    pub until: Option<u64>,
}

impl Mute {
    fn read(value: &Value) -> Self {
        let muted = value["muted"].as_bool().unwrap_or(false);
        Self {
            muted,
            until: value["mute_config"]["end_time"]
                .as_str()
                .and_then(iso_ms)
                .filter(|_| muted),
        }
    }

    pub fn active(&self, now: u64) -> bool {
        self.muted && self.until.is_none_or(|until| until > now)
    }
}

/// Which messages notify, Discord's `message_notifications`.
pub const LEVEL_ALL: u8 = 0;
pub const LEVEL_MENTIONS: u8 = 1;
pub const LEVEL_NOTHING: u8 = 2;

/// A level, or none for Discord's 3: "as the server (or category) says".
fn level(value: &Value) -> Option<u8> {
    match value.as_u64()? {
        0 => Some(LEVEL_ALL),
        1 => Some(LEVEL_MENTIONS),
        2 => Some(LEVEL_NOTHING),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Override {
    pub mute: Mute,
    pub level: Option<u8>,
}

/// This account's notification settings for one server, or for its DMs:
/// what Discord's apps follow when they decide to notify.
#[derive(Debug, Clone, Default)]
pub struct NotifySettings {
    pub mute: Mute,
    pub level: Option<u8>,
    pub suppress_everyone: bool,
    pub suppress_roles: bool,
    pub overrides: HashMap<String, Override>,
}

impl NotifySettings {
    pub fn read(value: &Value) -> Self {
        Self {
            mute: Mute::read(value),
            level: level(&value["message_notifications"]),
            suppress_everyone: value["suppress_everyone"].as_bool().unwrap_or(false),
            suppress_roles: value["suppress_roles"].as_bool().unwrap_or(false),
            overrides: value["channel_overrides"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|channel| {
                    Some((
                        channel["channel_id"].as_str()?.to_owned(),
                        Override {
                            mute: Mute::read(channel),
                            level: level(&channel["message_notifications"]),
                        },
                    ))
                })
                .collect(),
        }
    }

    fn channel_muted(&self, channel: &str, now: u64) -> bool {
        self.overrides.get(channel).is_some_and(|o| o.mute.active(now))
    }
}

/// Unix milliseconds of an ISO 8601 time such as Discord writes.
pub fn iso_ms(text: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let rest = text.get(19..)?;
    let (millis, zone) = match rest.strip_prefix('.') {
        Some(rest) => {
            let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            let millis = format!("{:0<3}", &rest[..digits.min(3)]);
            (millis.parse::<i64>().ok()?, &rest[digits..])
        }
        None => (0, rest),
    };
    let offset = match zone {
        "" | "Z" => 0,
        zone => {
            let sign = if zone.starts_with('-') { -1 } else { 1 };
            let hours: i64 = zone.get(1..3)?.parse().ok()?;
            let minutes: i64 = zone.get(4..6)?.parse().ok()?;
            sign * (hours * 60 + minutes) * 60
        }
    };
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    u64::try_from(seconds * 1000 + millis).ok()
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Messages people write, as opposed to joins, pins and other notices:
/// only these notify.
pub fn written(kind: i64) -> bool {
    matches!(kind, 0 | 19 | 20 | 23)
}

#[derive(Debug, Clone, Default)]
pub struct Guild {
    pub id: String,
    pub name: String,
    /// The server's own default level, for members who chose none.
    pub default_level: u8,
    pub icon: String,
    pub owner: String,
    pub roles: HashMap<String, u64>,
    pub role_names: HashMap<String, String>,
    pub channels: Vec<Channel>,
    pub my_roles: Vec<String>,
    pub nicks: HashMap<String, String>,
}

#[derive(Debug, Clone, Default)]
pub struct Private {
    pub id: String,
    pub kind: i64,
    pub name: String,
    pub recipients: Vec<String>,
    pub last_message: u64,
    /// A message request or spam: Discord's apps don't notify of these.
    pub request: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Read {
    pub last: u64,
    pub mentions: u64,
}

#[derive(Debug, Clone, Default)]
pub struct VoiceState {
    pub user: String,
    pub channel: String,
    pub muted: bool,
    pub deafened: bool,
    pub streaming: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Relationship {
    pub user: String,
    pub kind: i64,
}

#[derive(Debug, Default)]
pub struct Store {
    pub ready: bool,
    pub me: Option<User>,
    pub status: String,
    pub users: HashMap<String, User>,
    pub guilds: Vec<Guild>,
    pub private: Vec<Private>,
    pub reads: HashMap<String, Read>,
    pub presences: HashMap<String, String>,
    pub relationships: Vec<Relationship>,
    pub voice: HashMap<String, Vec<VoiceState>>,
    /// Notification settings by server id, "" for DMs.
    pub notify: HashMap<String, NotifySettings>,
    /// The server and channel the app shows.
    pub focus: (String, String),
    /// The open channel's messages, oldest first, as Discord sent them.
    pub messages: Option<(String, Vec<Value>)>,
}

static STORE: OnceLock<Mutex<Store>> = OnceLock::new();

pub fn store() -> MutexGuard<'static, Store> {
    STORE
        .get_or_init(|| Mutex::new(Store::default()))
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
}

pub fn snowflake(value: &Value) -> u64 {
    value
        .as_str()
        .and_then(|text| text.parse().ok())
        .or_else(|| value.as_u64())
        .unwrap_or(0)
}

fn bits(value: &Value) -> u64 {
    value
        .as_str()
        .and_then(|text| text.parse().ok())
        .or_else(|| value.as_u64())
        .unwrap_or(0)
}

/// Lists Discord sends either plainly or as `{"entries": [...]}`.
fn entries(value: &Value) -> impl Iterator<Item = &Value> {
    value
        .as_array()
        .or_else(|| value["entries"].as_array())
        .into_iter()
        .flatten()
}

pub fn channel_from(value: &Value) -> Option<Channel> {
    Some(Channel {
        id: value["id"].as_str()?.to_owned(),
        name: value["name"].as_str().unwrap_or_default().to_owned(),
        kind: value["type"].as_i64().unwrap_or(-1),
        parent: value["parent_id"].as_str().unwrap_or_default().to_owned(),
        position: value["position"].as_i64().unwrap_or(0),
        topic: value["topic"].as_str().unwrap_or_default().to_owned(),
        last_message: snowflake(&value["last_message_id"]),
        overwrites: value["permission_overwrites"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| {
                Some(Overwrite {
                    id: o["id"].as_str()?.to_owned(),
                    member: o["type"].as_i64() == Some(1) || o["type"].as_str() == Some("member"),
                    allow: bits(&o["allow"]),
                    deny: bits(&o["deny"]),
                })
            })
            .collect(),
    })
}

pub fn guild_from(value: &Value) -> Option<Guild> {
    let properties = &value["properties"];
    let field = |name: &str| {
        value[name]
            .as_str()
            .or_else(|| properties[name].as_str())
            .unwrap_or_default()
            .to_owned()
    };
    let id = value["id"].as_str()?.to_owned();
    let default_level = level(&properties["default_message_notifications"])
        .or_else(|| level(&value["default_message_notifications"]))
        .unwrap_or(LEVEL_MENTIONS);
    let mut guild = Guild {
        default_level,
        name: field("name"),
        icon: field("icon"),
        owner: field("owner_id"),
        ..Guild::default()
    };
    for role in value["roles"].as_array().into_iter().flatten() {
        if let Some(role_id) = role["id"].as_str() {
            guild.roles.insert(role_id.to_owned(), bits(&role["permissions"]));
            if let Some(name) = role["name"].as_str() {
                guild.role_names.insert(role_id.to_owned(), name.to_owned());
            }
        }
    }
    guild.channels = value["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(channel_from)
        .collect();
    guild.id = id;
    Some(guild)
}

pub fn private_from(value: &Value) -> Option<Private> {
    let kind = value["type"].as_i64()?;
    if !matches!(kind, 1 | 3) {
        return None;
    }
    let mut recipients: Vec<String> = value["recipient_ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect();
    if recipients.is_empty() {
        recipients = value["recipients"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|user| user["id"].as_str().map(str::to_owned))
            .collect();
    }
    Some(Private {
        id: value["id"].as_str()?.to_owned(),
        kind,
        name: value["name"].as_str().unwrap_or_default().to_owned(),
        recipients,
        last_message: snowflake(&value["last_message_id"]),
        request: value["is_message_request"] == true || value["is_spam"] == true,
    })
}

impl Store {
    pub fn me_id(&self) -> &str {
        self.me.as_ref().map(|me| me.id.as_str()).unwrap_or_default()
    }

    pub fn learn_user(&mut self, value: &Value) {
        if let Some(user) = User::from_value(value) {
            self.users.insert(user.id.clone(), user);
        }
    }

    /// Takes in READY.
    pub fn load_ready(&mut self, ready: &Value) {
        let focus = std::mem::take(&mut self.focus);
        *self = Store::default();
        self.focus = focus;
        self.me = User::from_value(&ready["user"]);
        if let Some(me) = &self.me {
            self.users.insert(me.id.clone(), me.clone());
        }
        self.status = ready["sessions"]
            .as_array()
            .and_then(|sessions| sessions.first())
            .and_then(|session| session["status"].as_str())
            .unwrap_or("online")
            .to_owned();
        for user in ready["users"].as_array().into_iter().flatten() {
            self.learn_user(user);
        }
        for guild in ready["guilds"].as_array().into_iter().flatten() {
            if let Some(guild) = guild_from(guild) {
                self.guilds.push(guild);
            }
        }
        self.learn_members(&ready["guilds"], &ready["merged_members"]);
        for channel in ready["private_channels"].as_array().into_iter().flatten() {
            for user in channel["recipients"].as_array().into_iter().flatten() {
                self.learn_user(user);
            }
            if let Some(private) = private_from(channel) {
                self.private.push(private);
            }
        }
        for read in entries(&ready["read_state"]) {
            if read["read_state_type"].as_u64().unwrap_or(0) != 0 {
                continue;
            }
            if let Some(channel) = read["id"].as_str() {
                self.reads.insert(
                    channel.to_owned(),
                    Read {
                        last: snowflake(&read["last_message_id"]),
                        mentions: read["mention_count"].as_u64().unwrap_or(0),
                    },
                );
            }
        }
        for relationship in ready["relationships"].as_array().into_iter().flatten() {
            self.relationship(relationship);
        }
        for settings in entries(&ready["user_guild_settings"]) {
            self.guild_settings(settings);
        }
        self.voice_states(&ready["guilds"]);
        self.ready = true;
    }

    /// Takes in READY_SUPPLEMENTAL: presences, voice states, more DMs.
    pub fn load_supplemental(&mut self, data: &Value) {
        for presence in data["merged_presences"]["friends"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let (Some(user), Some(status)) =
                (presence["user_id"].as_str(), presence["status"].as_str())
            {
                self.presences.insert(user.to_owned(), status.to_owned());
            }
        }
        for presence in data["merged_presences"]["guilds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_array)
            .flatten()
        {
            if let (Some(user), Some(status)) =
                (presence["user_id"].as_str(), presence["status"].as_str())
            {
                self.presences
                    .entry(user.to_owned())
                    .or_insert_with(|| status.to_owned());
            }
        }
        for channel in data["lazy_private_channels"].as_array().into_iter().flatten() {
            if let Some(private) = private_from(channel) {
                if !self.private.iter().any(|known| known.id == private.id) {
                    self.private.push(private);
                }
            }
        }
        self.voice_states(&data["guilds"]);
        self.learn_members(&data["guilds"], &data["merged_members"]);
    }

    fn learn_members(&mut self, guilds: &Value, merged: &Value) {
        let me = self.me_id().to_owned();
        let guilds = guilds.as_array().into_iter().flatten();
        let merged = merged.as_array().into_iter().flatten();
        for (guild, members) in guilds.zip(merged) {
            let Some(id) = guild["id"].as_str() else {
                continue;
            };
            let Some(known) = self.guilds.iter_mut().find(|known| known.id == id) else {
                continue;
            };
            for member in members.as_array().into_iter().flatten() {
                let user = member["user_id"]
                    .as_str()
                    .or_else(|| member["user"]["id"].as_str())
                    .unwrap_or_default();
                if let Some(nick) = member["nick"].as_str() {
                    known.nicks.insert(user.to_owned(), nick.to_owned());
                }
                if user == me {
                    known.my_roles = member["roles"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|role| role.as_str().map(str::to_owned))
                        .collect();
                }
            }
        }
    }

    fn voice_states(&mut self, guilds: &Value) {
        for guild in guilds.as_array().into_iter().flatten() {
            let (Some(id), Some(states)) = (guild["id"].as_str(), guild["voice_states"].as_array())
            else {
                continue;
            };
            let list: Vec<VoiceState> = states.iter().filter_map(voice_state).collect();
            for state in states {
                self.learn_user(&state["member"]["user"]);
            }
            self.voice.insert(id.to_owned(), list);
        }
    }

    /// A VOICE_STATE_UPDATE; returns the server it changed.
    pub fn voice_update(&mut self, data: &Value) -> Option<String> {
        let guild = data["guild_id"].as_str()?.to_owned();
        let user = data["user_id"].as_str()?.to_owned();
        self.learn_user(&data["member"]["user"]);
        let list = self.voice.entry(guild.clone()).or_default();
        list.retain(|state| state.user != user);
        if let Some(state) = voice_state(data) {
            list.push(state);
        }
        Some(guild)
    }

    pub fn relationship(&mut self, value: &Value) {
        let user = value["user_id"]
            .as_str()
            .or_else(|| value["id"].as_str())
            .or_else(|| value["user"]["id"].as_str());
        let Some(user) = user.map(str::to_owned) else {
            return;
        };
        self.learn_user(&value["user"]);
        self.relationships.retain(|known| known.user != user);
        if let Some(kind) = value["type"].as_i64() {
            self.relationships.push(Relationship { user, kind });
        }
    }

    /// One server's notification settings, from READY or
    /// USER_GUILD_SETTINGS_UPDATE.
    pub fn guild_settings(&mut self, value: &Value) {
        let key = value["guild_id"].as_str().unwrap_or_default().to_owned();
        self.notify.insert(key, NotifySettings::read(value));
    }

    /// Whether a server message calls on this account: by name, or through
    /// @everyone, @here or one of its roles unless it turned those off for
    /// the server.
    pub fn mentions_me(&self, message: &Value) -> bool {
        let me = self.me_id();
        if me.is_empty() || message["author"]["id"].as_str() == Some(me) {
            return false;
        }
        let named = message["mentions"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|user| user["id"].as_str() == Some(me));
        if named {
            return true;
        }
        let guild_id = message["guild_id"].as_str().unwrap_or_default();
        let settings = self.notify.get(guild_id);
        let everyone = message["mention_everyone"].as_bool().unwrap_or(false)
            && !settings.is_some_and(|s| s.suppress_everyone);
        let role = !settings.is_some_and(|s| s.suppress_roles)
            && self.guild(guild_id).is_some_and(|guild| {
                message["mention_roles"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .any(|role| guild.my_roles.iter().any(|mine| mine == role))
            });
        everyone || role
    }

    /// Whether a new message should notify, as Discord's apps decide: a DM
    /// unless muted, a request or from someone blocked; in a server the
    /// channel's level, else its category's, else this account's for the
    /// server, else the server's default. Mutes leave only mentions.
    pub fn notifies(&self, message: &Value, now: u64) -> bool {
        let me = self.me_id();
        let author = message["author"]["id"].as_str().unwrap_or_default();
        if author.is_empty() || author == me || !written(message["type"].as_i64().unwrap_or(0)) {
            return false;
        }
        if self.relationships.iter().any(|r| r.user == author && r.kind == 2) {
            return false;
        }
        let Some(channel) = message["channel_id"].as_str() else {
            return false;
        };
        let Some(guild_id) = message["guild_id"].as_str() else {
            if self.private.iter().any(|p| p.id == channel && p.request) {
                return false;
            }
            return !self
                .notify
                .get("")
                .is_some_and(|settings| settings.channel_muted(channel, now));
        };
        let guild = self.guild(guild_id);
        let category = guild
            .and_then(|guild| guild.channels.iter().find(|c| c.id == channel))
            .map(|c| c.parent.as_str())
            .filter(|parent| !parent.is_empty());
        let default = guild.map_or(LEVEL_MENTIONS, |guild| guild.default_level);
        let settings = self.notify.get(guild_id);
        let level = settings
            .and_then(|s| {
                [Some(channel), category]
                    .into_iter()
                    .flatten()
                    .find_map(|place| s.overrides.get(place)?.level)
                    .or(s.level)
            })
            .unwrap_or(default);
        let muted = settings.is_some_and(|s| {
            s.mute.active(now)
                || [Some(channel), category]
                    .into_iter()
                    .flatten()
                    .any(|place| s.channel_muted(place, now))
        });
        match level {
            LEVEL_NOTHING => false,
            LEVEL_ALL if !muted => true,
            _ => self.mentions_me(message),
        }
    }

    pub fn remove_relationship(&mut self, user: &str) {
        self.relationships.retain(|known| known.user != user);
    }

    pub fn guild(&self, id: &str) -> Option<&Guild> {
        self.guilds.iter().find(|guild| guild.id == id)
    }

    pub fn guild_of_channel(&self, channel: &str) -> Option<&Guild> {
        self.guilds
            .iter()
            .find(|guild| guild.channels.iter().any(|known| known.id == channel))
    }

    pub fn channel_name(&self, id: &str) -> Option<String> {
        self.guilds
            .iter()
            .flat_map(|guild| guild.channels.iter())
            .find(|channel| channel.id == id)
            .map(|channel| channel.name.clone())
    }

    pub fn role_name(&self, id: &str) -> Option<String> {
        self.guilds
            .iter()
            .find_map(|guild| guild.role_names.get(id).cloned())
    }

    pub fn user_name(&self, id: &str) -> Option<String> {
        self.users.get(id).map(|user| user.display().to_owned())
    }

    /// A new message: its channel's newest, and for one this account sent,
    /// read. Returns whether the channel became unread.
    pub fn message_created(&mut self, channel: &str, id: u64, mine: bool, mentions_me: bool) {
        for guild in &mut self.guilds {
            if let Some(known) = guild.channels.iter_mut().find(|known| known.id == channel) {
                known.last_message = known.last_message.max(id);
            }
        }
        let dm = if let Some(private) = self.private.iter_mut().find(|known| known.id == channel) {
            private.last_message = private.last_message.max(id);
            true
        } else {
            false
        };
        let read = self.reads.entry(channel.to_owned()).or_default();
        if mine {
            read.last = read.last.max(id);
            read.mentions = 0;
        } else if mentions_me || dm {
            read.mentions += 1;
        }
    }

    pub fn ack(&mut self, channel: &str, id: u64) {
        let read = self.reads.entry(channel.to_owned()).or_default();
        read.last = read.last.max(id);
        read.mentions = 0;
    }

    /// Whether a channel has messages past this account's read state, and
    /// how many call on it. Channels never read count as read, as there is no
    /// telling what is new in them.
    pub fn unread(&self, channel: &str, last_message: u64) -> (bool, u64) {
        match self.reads.get(channel) {
            Some(read) => (last_message > read.last, read.mentions),
            None => (false, 0),
        }
    }

    /// What this account may do in a channel of `guild`.
    pub fn permissions(&self, guild: &Guild, channel: &Channel) -> u64 {
        let me = self.me_id();
        if guild.roles.is_empty() {
            return ALL;
        }
        if !guild.owner.is_empty() && guild.owner == me {
            return ALL;
        }
        let mut permissions = guild.roles.get(&guild.id).copied().unwrap_or(0);
        for role in &guild.my_roles {
            permissions |= guild.roles.get(role).copied().unwrap_or(0);
        }
        if permissions & ADMINISTRATOR != 0 {
            return ALL;
        }
        if let Some(everyone) = channel
            .overwrites
            .iter()
            .find(|o| !o.member && o.id == guild.id)
        {
            permissions = (permissions & !everyone.deny) | everyone.allow;
        }
        let (allow, deny) = channel
            .overwrites
            .iter()
            .filter(|o| !o.member && guild.my_roles.contains(&o.id))
            .fold((0, 0), |(allow, deny), o| (allow | o.allow, deny | o.deny));
        permissions = (permissions & !deny) | allow;
        if let Some(member) = channel.overwrites.iter().find(|o| o.member && o.id == me) {
            permissions = (permissions & !member.deny) | member.allow;
        }
        permissions
    }

    pub fn visible(&self, guild: &Guild, channel: &Channel) -> bool {
        self.permissions(guild, channel) & VIEW_CHANNEL != 0
    }

    pub fn guild_unread(&self, guild: &Guild) -> (bool, u64) {
        let mut unread = false;
        let mut mentions = 0;
        for channel in &guild.channels {
            if !matches!(channel.kind, 0 | 5) || !self.visible(guild, channel) {
                continue;
            }
            let (new, count) = self.unread(&channel.id, channel.last_message);
            unread |= new;
            mentions += count;
        }
        (unread, mentions)
    }

    pub fn guild_lines(&self) -> Vec<(String, Vec<String>)> {
        let mut lines = vec![("guilds_begin".to_owned(), vec![])];
        for guild in &self.guilds {
            let (unread, mentions) = self.guild_unread(guild);
            lines.push((
                "guild".into(),
                vec![
                    guild.id.clone(),
                    guild.name.clone(),
                    guild.icon.clone(),
                    flag(unread),
                    mentions.to_string(),
                ],
            ));
        }
        lines.push(("guilds_end".into(), vec![]));
        lines
    }

    pub fn private_name(&self, private: &Private) -> String {
        if !private.name.is_empty() {
            return private.name.clone();
        }
        let names: Vec<String> = private
            .recipients
            .iter()
            .map(|id| self.user_name(id).unwrap_or_else(|| "Unknown".into()))
            .collect();
        if names.is_empty() {
            "Direct message".into()
        } else {
            names.join(", ")
        }
    }

    pub fn dm_lines(&self) -> Vec<(String, Vec<String>)> {
        let mut private: Vec<&Private> = self.private.iter().collect();
        private.sort_by_key(|channel| std::cmp::Reverse(channel.last_message.max(snowflake_id(&channel.id))));
        let mut lines = vec![("dms_begin".to_owned(), vec![])];
        for channel in private {
            let group = channel.kind == 3 || channel.recipients.len() > 1;
            let user = if group { None } else { channel.recipients.first() };
            let avatar = user
                .and_then(|id| self.users.get(id))
                .and_then(|user| user.avatar.clone())
                .unwrap_or_default();
            let status = user
                .and_then(|id| self.presences.get(id).cloned())
                .unwrap_or_else(|| "offline".into());
            let (unread, mentions) = self.unread(&channel.id, channel.last_message);
            lines.push((
                "dm".into(),
                vec![
                    channel.id.clone(),
                    self.private_name(channel),
                    user.cloned().unwrap_or_default(),
                    avatar,
                    status,
                    flag(unread),
                    mentions.to_string(),
                    flag(group),
                ],
            ));
        }
        lines.push(("dms_end".into(), vec![]));
        lines
    }

    pub fn friend_lines(&self) -> Vec<(String, Vec<String>)> {
        let mut lines = vec![("friends_begin".to_owned(), vec![])];
        let mut list: Vec<&Relationship> = self.relationships.iter().collect();
        list.sort_by_key(|relationship| {
            self.user_name(&relationship.user)
                .unwrap_or_default()
                .to_lowercase()
        });
        for relationship in list {
            let kind = match relationship.kind {
                1 => "friend",
                2 => "blocked",
                3 => "incoming",
                4 => "outgoing",
                _ => continue,
            };
            let user = self.users.get(&relationship.user);
            lines.push((
                "friend".into(),
                vec![
                    relationship.user.clone(),
                    user.map(|user| user.display().to_owned()).unwrap_or_default(),
                    user.map(|user| user.username.clone()).unwrap_or_default(),
                    user.and_then(|user| user.avatar.clone()).unwrap_or_default(),
                    kind.into(),
                    self.presences
                        .get(&relationship.user)
                        .cloned()
                        .unwrap_or_else(|| "offline".into()),
                ],
            ));
        }
        lines.push(("friends_end".into(), vec![]));
        lines
    }

    pub fn voice_lines(&self, guild: &str) -> Vec<(String, Vec<String>)> {
        let mut lines = Vec::new();
        let names = self.guild(guild).map(|guild| &guild.nicks);
        for state in self.voice.get(guild).into_iter().flatten() {
            let user = self.users.get(&state.user);
            let name = names
                .and_then(|nicks| nicks.get(&state.user).cloned())
                .or_else(|| user.map(|user| user.display().to_owned()))
                .unwrap_or_else(|| "Someone".into());
            let mut flags = String::new();
            if state.muted {
                flags.push('m');
            }
            if state.deafened {
                flags.push('d');
            }
            if state.streaming {
                flags.push('s');
            }
            lines.push((
                "voice_member".into(),
                vec![
                    state.channel.clone(),
                    state.user.clone(),
                    name,
                    user.and_then(|user| user.avatar.clone()).unwrap_or_default(),
                    flags,
                ],
            ));
        }
        lines
    }

    /// A server's channels in Discord's order, those this account may see.
    pub fn channel_lines(&self, guild_id: &str) -> Option<Vec<(String, Vec<String>)>> {
        let guild = self.guild(guild_id)?;
        let visible: Vec<&Channel> = guild
            .channels
            .iter()
            .filter(|channel| matches!(channel.kind, 0 | 2 | 5 | 13))
            .filter(|channel| self.visible(guild, channel))
            .collect();
        let categories: Vec<&Channel> = guild
            .channels
            .iter()
            .filter(|channel| channel.kind == 4)
            .collect();
        let mut lines = vec![("channels_begin".to_owned(), vec![guild.id.clone()])];
        for channel in sort_channels(visible, &categories) {
            let (unread, mentions) = if channel.kind == 4 || matches!(channel.kind, 2 | 13) {
                (false, 0)
            } else {
                self.unread(&channel.id, channel.last_message)
            };
            lines.push((
                "channel".into(),
                vec![
                    channel.id.clone(),
                    channel.name.clone(),
                    kind_name(channel.kind).into(),
                    channel.parent.clone(),
                    flag(unread),
                    mentions.to_string(),
                    channel.topic.clone(),
                ],
            ));
        }
        lines.extend(self.voice_lines(guild_id));
        lines.push(("channels_end".into(), vec![guild.id.clone()]));
        Some(lines)
    }
}

fn snowflake_id(id: &str) -> u64 {
    id.parse().unwrap_or(0)
}

fn voice_state(value: &Value) -> Option<VoiceState> {
    let channel = value["channel_id"].as_str()?;
    Some(VoiceState {
        user: value["user_id"].as_str()?.to_owned(),
        channel: channel.to_owned(),
        muted: value["self_mute"].as_bool().unwrap_or(false) || value["mute"].as_bool().unwrap_or(false),
        deafened: value["self_deaf"].as_bool().unwrap_or(false) || value["deaf"].as_bool().unwrap_or(false),
        streaming: value["self_stream"].as_bool().unwrap_or(false),
    })
}

pub fn flag(value: bool) -> String {
    if value { "1" } else { "0" }.into()
}

pub fn kind_name(kind: i64) -> &'static str {
    match kind {
        2 => "voice",
        4 => "category",
        5 => "news",
        13 => "stage",
        15 | 16 => "forum",
        _ => "text",
    }
}

/// Discord's order: channels without a category first, then each category
/// by position with its channels; text-like channels before voice-like ones.
/// Categories without a channel to show are left out.
pub fn sort_channels<'a>(channels: Vec<&'a Channel>, categories: &[&'a Channel]) -> Vec<&'a Channel> {
    let voice_like = |channel: &Channel| matches!(channel.kind, 2 | 13);
    let order = |a: &&Channel, b: &&Channel| {
        voice_like(a)
            .cmp(&voice_like(b))
            .then(a.position.cmp(&b.position))
            .then(snowflake_id(&a.id).cmp(&snowflake_id(&b.id)))
    };
    let known = |parent: &str| categories.iter().any(|category| category.id == parent);
    let mut out = Vec::new();
    let mut loose: Vec<&Channel> = channels
        .iter()
        .copied()
        .filter(|channel| channel.parent.is_empty() || !known(&channel.parent))
        .collect();
    loose.sort_by(order);
    out.extend(loose);
    let mut sorted_categories = categories.to_vec();
    sorted_categories.sort_by(|a, b| {
        a.position
            .cmp(&b.position)
            .then(snowflake_id(&a.id).cmp(&snowflake_id(&b.id)))
    });
    for category in sorted_categories {
        let mut children: Vec<&Channel> = channels
            .iter()
            .copied()
            .filter(|channel| channel.parent == category.id)
            .collect();
        if children.is_empty() {
            continue;
        }
        children.sort_by(order);
        out.push(category);
        out.extend(children);
    }
    out
}

// ---------------------------------------------------------------- messages

/// Message text as the app shows it: mentions, channels, roles and custom
/// emoji written out, markdown markers removed.
pub fn readable(content: &str, message: &Value, store: Option<&Store>) -> String {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find('>') else {
            out.push_str(tail);
            rest = "";
            break;
        };
        let inner = &tail[1..end];
        out.push_str(&tag_text(inner, message, store).unwrap_or_else(|| tail[..=end].to_owned()));
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    strip_markdown(&out)
}

fn tag_text(inner: &str, message: &Value, store: Option<&Store>) -> Option<String> {
    if let Some(id) = inner
        .strip_prefix("@!")
        .or_else(|| inner.strip_prefix('@').filter(|id| !id.starts_with('&')))
    {
        let mentioned = message["mentions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|user| user["id"].as_str() == Some(id));
        let name = mentioned
            .and_then(|user| {
                user["member"]["nick"]
                    .as_str()
                    .or_else(|| user["global_name"].as_str())
                    .or_else(|| user["username"].as_str())
            })
            .map(str::to_owned)
            .or_else(|| store.and_then(|store| store.user_name(id)))
            .unwrap_or_else(|| "unknown-user".into());
        return Some(format!("@{name}"));
    }
    if let Some(id) = inner.strip_prefix("@&") {
        let name = store
            .and_then(|store| store.role_name(id))
            .unwrap_or_else(|| "role".into());
        return Some(format!("@{name}"));
    }
    if let Some(id) = inner.strip_prefix('#') {
        let name = message["mention_channels"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|channel| channel["id"].as_str() == Some(id))
            .and_then(|channel| channel["name"].as_str().map(str::to_owned))
            .or_else(|| store.and_then(|store| store.channel_name(id)))
            .unwrap_or_else(|| "channel".into());
        return Some(format!("#{name}"));
    }
    let emoji = inner.strip_prefix("a:").or_else(|| inner.strip_prefix(':'));
    if let Some(emoji) = emoji {
        let name = emoji.split(':').next().unwrap_or_default();
        return Some(format!(":{name}:"));
    }
    if let Some(time) = inner.strip_prefix("t:") {
        let seconds: i64 = time.split(':').next()?.parse().ok()?;
        return Some(crate::discord_store::date_text(seconds));
    }
    None
}

pub fn date_text(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let (y, m, d) = civil(days);
    let rest = seconds.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rest / 3600, rest / 60 % 60)
}

fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn strip_markdown(text: &str) -> String {
    let mut out = text.replace("```", "");
    for marker in ["**", "__", "~~", "||"] {
        out = out.replace(marker, "");
    }
    // Inline code and headings.
    out = out.replace('`', "");
    out.lines()
        .map(|line| {
            line.strip_prefix("### ")
                .or_else(|| line.strip_prefix("## "))
                .or_else(|| line.strip_prefix("# "))
                .or_else(|| line.strip_prefix("-# "))
                .unwrap_or(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

fn author_name(message: &Value) -> String {
    message["member"]["nick"]
        .as_str()
        .or_else(|| message["author"]["global_name"].as_str())
        .or_else(|| message["author"]["username"].as_str())
        .unwrap_or("Unknown")
        .to_owned()
}

fn system_text(kind: i64, author: &str, message: &Value) -> Option<String> {
    let other = message["mentions"][0]["global_name"]
        .as_str()
        .or_else(|| message["mentions"][0]["username"].as_str())
        .unwrap_or("someone");
    Some(match kind {
        1 => format!("{author} added {other} to the group."),
        2 => format!("{author} removed {other} from the group."),
        3 => format!("{author} started a call."),
        4 => format!("{author} changed the channel name."),
        5 => format!("{author} changed the channel icon."),
        6 => format!("{author} pinned a message to this channel."),
        7 => format!("{author} joined the server."),
        8 => format!("{author} boosted the server!"),
        9..=11 => format!("{author} boosted the server to a new level!"),
        12 => format!("{author} followed a channel into this one."),
        18 => format!("{author} started a thread."),
        _ => return None,
    })
}

/// The fields of a `message` line after its channel.
pub fn message_fields(message: &Value, me: &str, store: Option<&Store>) -> Option<Vec<String>> {
    let id = message["id"].as_str()?.to_owned();
    let author_id = message["author"]["id"].as_str().unwrap_or_default().to_owned();
    let author = author_name(message);
    let kind = message["type"].as_i64().unwrap_or(0);
    let system = !matches!(kind, 0 | 19 | 20 | 23);
    let mut content = if system {
        system_text(kind, &author, message).unwrap_or_default()
    } else {
        readable(message["content"].as_str().unwrap_or_default(), message, store)
    };
    if content.is_empty() {
        let embed = &message["embeds"][0];
        let title = embed["title"]
            .as_str()
            .or_else(|| embed["description"].as_str())
            .or_else(|| embed["url"].as_str());
        if let Some(title) = title {
            content = readable(title, message, store);
        }
    }
    for sticker in message["sticker_items"].as_array().into_iter().flatten() {
        if let Some(name) = sticker["name"].as_str() {
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str(&format!("[Sticker: {name}]"));
        }
    }
    let mentions_me = match store {
        Some(store) if !message["guild_id"].is_null() => store.mentions_me(message),
        _ => {
            message["mention_everyone"].as_bool().unwrap_or(false)
                || message["mentions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|user| user["id"].as_str() == Some(me))
        }
    };
    let mut flags = String::new();
    if !message["edited_timestamp"].is_null() {
        flags.push('e');
    }
    if !me.is_empty() && author_id == me {
        flags.push('m');
    }
    if message["pinned"].as_bool().unwrap_or(false) {
        flags.push('p');
    }
    if system {
        flags.push('s');
    }
    if mentions_me && author_id != me {
        flags.push('@');
    }
    let reply = &message["referenced_message"];
    let (reply_author, reply_text) = if reply.is_object() {
        let text = readable(reply["content"].as_str().unwrap_or_default(), reply, store);
        let short: String = text.chars().take(120).collect();
        (author_name(reply), short.replace('\n', " "))
    } else {
        (String::new(), String::new())
    };
    let attachments: Vec<String> = message["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|file| file["filename"].as_str().map(str::to_owned))
        .collect();
    let reactions: Vec<String> = message["reactions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|reaction| {
            let emoji = &reaction["emoji"];
            let name = match emoji["id"].as_str() {
                Some(_) => format!(":{}:", emoji["name"].as_str().unwrap_or("emoji")),
                None => emoji["name"].as_str()?.to_owned(),
            };
            let count = reaction["count"].as_u64().unwrap_or(1);
            let mine = reaction["me"].as_bool().unwrap_or(false);
            Some(format!("{count}\t{}\t{name}", if mine { 1 } else { 0 }))
        })
        .collect();
    Some(vec![
        id,
        author_id,
        author,
        message["author"]["avatar"].as_str().unwrap_or_default().to_owned(),
        message["timestamp"].as_str().unwrap_or_default().to_owned(),
        flags,
        content,
        reply_author,
        reply_text,
        attachments.join("\n"),
        reactions.join("\n"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ready() -> Value {
        json!({
            "user": {"id": "1", "username": "me", "global_name": "Me", "avatar": "a1"},
            "users": [{"id": "2", "username": "ann", "global_name": "Ann", "avatar": "a2"},
                      {"id": "3", "username": "bob", "global_name": null, "avatar": null}],
            "guilds": [{
                "id": "10",
                "properties": {"name": "Owls", "icon": "i10", "owner_id": "99"},
                "roles": [{"id": "10", "name": "@everyone", "permissions": "1024"},
                          {"id": "20", "name": "Staff", "permissions": "0"}],
                "channels": [
                    {"id": "100", "type": 4, "name": "Text", "position": 1},
                    {"id": "101", "type": 0, "name": "general", "parent_id": "100", "position": 0, "last_message_id": "500"},
                    {"id": "102", "type": 0, "name": "staff", "parent_id": "100", "position": 1,
                     "permission_overwrites": [{"id": "10", "type": 0, "allow": "0", "deny": "1024"},
                                               {"id": "20", "type": 0, "allow": "1024", "deny": "0"}]},
                    {"id": "103", "type": 2, "name": "Lounge", "parent_id": "100", "position": 0},
                    {"id": "104", "type": 0, "name": "loose", "position": 5},
                    {"id": "105", "type": 4, "name": "Empty", "position": 0}
                ],
                "voice_states": [{"user_id": "2", "channel_id": "103", "self_mute": true}]
            }],
            "merged_members": [[{"user_id": "1", "roles": [], "nick": null}]],
            "private_channels": [
                {"id": "200", "type": 1, "recipient_ids": ["2"], "last_message_id": "700"},
                {"id": "201", "type": 3, "name": "", "recipient_ids": ["2", "3"], "last_message_id": "900"}
            ],
            "read_state": {"entries": [
                {"id": "101", "last_message_id": "400", "mention_count": 2},
                {"id": "200", "last_message_id": "700", "mention_count": 0}
            ]},
            "relationships": [{"id": "2", "type": 1}, {"id": "3", "type": 3}]
        })
    }

    #[test]
    fn loads_ready_and_hides_channels_this_account_cannot_see() {
        let mut store = Store::default();
        store.load_ready(&ready());
        let lines = store.channel_lines("10").unwrap();
        let names: Vec<&str> = lines
            .iter()
            .filter(|(verb, _)| verb == "channel")
            .map(|(_, args)| args[1].as_str())
            .collect();
        assert_eq!(names, ["loose", "Text", "general", "Lounge"]);
        let general = lines.iter().find(|(_, args)| args.first().map(String::as_str) == Some("101")).unwrap();
        assert_eq!(general.1[4], "1");
        assert_eq!(general.1[5], "2");
        let voice = lines.iter().find(|(verb, _)| verb == "voice_member").unwrap();
        assert_eq!(voice.1, ["103", "2", "Ann", "a2", "m"]);
    }

    #[test]
    fn roles_and_admin_open_channels() {
        let mut store = Store::default();
        store.load_ready(&ready());
        store.guilds[0].my_roles = vec!["20".into()];
        let guild = store.guilds[0].clone();
        let staff = guild.channels.iter().find(|c| c.id == "102").unwrap();
        assert!(store.visible(&guild, staff));
        store.guilds[0].roles.insert("20".into(), ADMINISTRATOR);
        store.guilds[0].my_roles = vec!["20".into()];
        let guild = store.guilds[0].clone();
        assert_eq!(store.permissions(&guild, staff), ALL);
    }

    #[test]
    fn lists_dms_newest_first_with_unread_state() {
        let mut store = Store::default();
        store.load_ready(&ready());
        store.presences.insert("2".into(), "idle".into());
        let lines = store.dm_lines();
        assert_eq!(lines[1].1[0], "201");
        assert_eq!(lines[1].1[1], "Ann, bob");
        assert_eq!(lines[1].1[7], "1");
        assert_eq!(lines[2].1[..5], ["200", "Ann", "2", "a2", "idle"]);
        assert_eq!(lines[2].1[5], "0");
        store.message_created("200", 800, false, false);
        assert_eq!(store.unread("200", 800), (true, 1));
        store.ack("200", 800);
        assert_eq!(store.unread("200", 800), (false, 0));
    }

    #[test]
    fn lists_friends_and_requests() {
        let mut store = Store::default();
        store.load_ready(&ready());
        let lines = store.friend_lines();
        assert_eq!(lines[1].1[..5], ["2", "Ann", "ann", "a2", "friend"]);
        assert_eq!(lines[2].1[4], "incoming");
    }

    #[test]
    fn writes_out_mentions_and_markdown() {
        let message = json!({
            "id": "5", "type": 19, "content": "**hi** <@2> see <#101> <:pog:77> `code`",
            "author": {"id": "3", "username": "bob", "avatar": "b"},
            "mentions": [{"id": "2", "username": "ann", "global_name": "Ann"}],
            "timestamp": "2026-01-01T10:00:00+00:00",
            "edited_timestamp": "2026-01-01T10:01:00+00:00",
            "referenced_message": {"content": "earlier", "author": {"id": "2", "username": "ann"}},
            "attachments": [{"filename": "clip.mp4"}],
            "reactions": [{"emoji": {"id": null, "name": "\u{1F44D}"}, "count": 3, "me": true}]
        });
        let mut store = Store::default();
        store.load_ready(&ready());
        let fields = message_fields(&message, "2", Some(&store)).unwrap();
        assert_eq!(fields[6], "hi @Ann see #general :pog: code");
        assert_eq!(fields[5], "e@");
        assert_eq!(fields[7], "ann");
        assert_eq!(fields[8], "earlier");
        assert_eq!(fields[9], "clip.mp4");
        assert_eq!(fields[10], "3\t1\t\u{1F44D}");
    }

    fn settings_ready() -> Store {
        let mut ready = ready();
        ready["user_guild_settings"] = json!({"entries": [
            {"guild_id": "10", "message_notifications": 3, "muted": false, "suppress_everyone": true,
             "channel_overrides": [{"channel_id": "104", "message_notifications": 0, "muted": false},
                                   {"channel_id": "103", "message_notifications": 2, "muted": false}]},
            {"guild_id": null, "channel_overrides": [{"channel_id": "201", "muted": true, "mute_config": null}]}
        ]});
        ready["guilds"][0]["properties"]["default_message_notifications"] = json!(1);
        let mut store = Store::default();
        store.load_ready(&ready);
        store.guilds[0].my_roles = vec!["20".into()];
        store
    }

    fn message(channel: &str, guild: Option<&str>, extra: Value) -> Value {
        let mut message = json!({"id": "9", "type": 0, "channel_id": channel, "author": {"id": "3"}, "content": "hi"});
        if let Some(guild) = guild {
            message["guild_id"] = json!(guild);
        }
        for (key, value) in extra.as_object().unwrap() {
            message[key] = value.clone();
        }
        message
    }

    #[test]
    fn notifies_as_discords_settings_say() {
        let store = settings_ready();
        let now = now_ms();
        // Server default: mentions only.
        assert!(!store.notifies(&message("101", Some("10"), json!({})), now));
        assert!(store.notifies(&message("101", Some("10"), json!({"mentions": [{"id": "1"}]})), now));
        // @everyone suppressed for this server; role mentions are not.
        assert!(!store.notifies(&message("101", Some("10"), json!({"mention_everyone": true})), now));
        assert!(store.notifies(&message("101", Some("10"), json!({"mention_roles": ["20"]})), now));
        // A channel set to all messages, another set to nothing.
        assert!(store.notifies(&message("104", Some("10"), json!({})), now));
        assert!(!store.notifies(&message("103", Some("10"), json!({"mentions": [{"id": "1"}]})), now));
        // DMs notify unless muted; own messages and notices never.
        assert!(store.notifies(&message("200", None, json!({})), now));
        assert!(!store.notifies(&message("201", None, json!({})), now));
        assert!(!store.notifies(&message("200", None, json!({"author": {"id": "1"}})), now));
        assert!(!store.notifies(&message("200", None, json!({"type": 7})), now));
    }

    #[test]
    fn mutes_leave_only_mentions_until_they_end() {
        let mut store = settings_ready();
        let now = now_ms();
        store.notify.get_mut("10").unwrap().mute = Mute { muted: true, until: None };
        assert!(!store.notifies(&message("104", Some("10"), json!({})), now));
        assert!(store.notifies(&message("104", Some("10"), json!({"mentions": [{"id": "1"}]})), now));
        store.notify.get_mut("10").unwrap().mute = Mute { muted: true, until: Some(now - 1000) };
        assert!(store.notifies(&message("104", Some("10"), json!({})), now));
        assert_eq!(iso_ms("2030-01-01T00:00:00.000Z"), Some(1_893_456_000_000));
        assert_eq!(iso_ms("2030-01-01T01:00:00+01:00"), Some(1_893_456_000_000));
    }

    #[test]
    fn writes_system_messages() {
        let message = json!({"id": "6", "type": 7, "content": "", "author": {"id": "4", "username": "neo"}});
        let fields = message_fields(&message, "1", None).unwrap();
        assert_eq!(fields[6], "neo joined the server.");
        assert!(fields[5].contains('s'));
    }
}
