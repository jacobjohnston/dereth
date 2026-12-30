// Ported from ACE (ACEmulator), AGPL-3.0: Source/ACE.Common/MasterConfiguration.cs
//! `MasterConfiguration`: the root of the configuration (`empyrean.toml`, read by
//! [`crate::toml_config`]). The serde names are ACE's `Config.js` names, which the one-time
//! `Config.js` converter reads.

use serde::{Deserialize, Serialize};

use crate::dat_overlay_configuration::DatOverlayConfiguration;
use crate::database_configuration::DatabaseConfiguration;
use crate::ddd_configuration::DDDConfiguration;
use crate::era::EraConfiguration;
use crate::federation_configuration::FederationConfiguration;
use crate::game_configuration::GameConfiguration;
use crate::offline_configuration::OfflineConfiguration;
use crate::status_configuration::StatusConfiguration;

// ACE: MasterConfiguration
/// The whole configuration.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MasterConfiguration {
    // ACE: MasterConfiguration.Server
    /// `Server`.
    #[serde(rename = "Server")]
    pub server: GameConfiguration,

    // ACE: MasterConfiguration.MySql
    /// `MySql` in ACE; `[database]` in `empyrean.toml`.
    #[serde(rename = "MySql")]
    pub database: DatabaseConfiguration,

    // ACE: MasterConfiguration.Offline
    /// `Offline`.
    #[serde(rename = "Offline")]
    pub offline: OfflineConfiguration,

    // ACE: MasterConfiguration.DDD
    /// `DDD`.
    #[serde(rename = "DDD")]
    pub ddd: DDDConfiguration,

    /// Not ACE: the era the world plays (`[era]`).
    /// DIVERGE: an extra section; ACE has one set of rules.
    #[serde(rename = "Era")]
    pub era: EraConfiguration,
    /// `[portal_storms]`.
    #[serde(rename = "PortalStorms")]
    pub portal_storms: PortalStormConfiguration,

    /// Not ACE: the Sudden Season winter (`[sudden_season]`).
    /// DIVERGE (V-sudden-season): an extra section; ACE serves the files' own Regions.
    #[serde(rename = "SuddenSeason")]
    pub sudden_season: SuddenSeasonConfiguration,

    /// Not ACE: the world's data overlay over the base data files (`[dat_overlay]`).
    /// DIVERGE: an extra section; ACE serves whole data files.
    #[serde(rename = "DatOverlay")]
    pub dat_overlay: DatOverlayConfiguration,

    /// Not ACE: the status ping on the game port (`[status]`).
    /// DIVERGE: an extra section; ACE answers nothing about a world without a login (V442).
    #[serde(rename = "Status")]
    pub status: StatusConfiguration,

    /// Not ACE: the Dereth Network, this world's link to other worlds (`[federation]`).
    /// DIVERGE: an extra section; ACE has no network of worlds (V451).
    #[serde(rename = "Federation")]
    pub federation: FederationConfiguration,

    /// Not ACE: server-controlled AI Players (`[ai_players]`).
    #[serde(rename = "AiPlayers")]
    pub ai_players: AiPlayersConfiguration,

    /// Not ACE: AI Players who talk, through Claude (`[ai_chat]`).
    #[serde(rename = "AiChat")]
    pub ai_chat: AiChatConfiguration,

    /// Not ACE: the battles `@battle` starts (`[staged_battles]`).
    #[serde(rename = "StagedBattles")]
    pub staged_battles: StagedBattlesConfiguration,

    /// Not ACE: the server's log files (`[verbose_log]`).
    #[serde(rename = "VerboseLog")]
    pub verbose_log: VerboseLogConfiguration,
}

/// `empyrean.toml` -> `[verbose_log]`: the server's log files, one per log at a fixed name, each
/// trimmed to its newest half past `max_megabytes`. All off by default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VerboseLogConfiguration {
    /// The console's log lines, also to `server.log` (as `--log` does).
    #[serde(rename = "Server")]
    pub server: bool,
    /// Each AI Player's activity, events and conversations, to `ai-players.log` only.
    #[serde(rename = "AiPlayers")]
    pub ai_players: bool,
    /// The folder the files go in, relative to the folder the server runs in.
    #[serde(rename = "Directory")]
    pub directory: String,
    /// The largest a log file grows, in MB, before it is trimmed to its newest half; 0 for no cap.
    #[serde(rename = "MaxMegabytes")]
    pub max_megabytes: u64,
    /// The server log's write buffer, in KB.
    #[serde(rename = "ServerBufferKilobytes")]
    pub server_buffer_kilobytes: usize,
    /// The AI Players' log's write buffer, in KB.
    #[serde(rename = "AiPlayersBufferKilobytes")]
    pub ai_players_buffer_kilobytes: usize,
}

impl VerboseLogConfiguration {
    /// The file the server log goes in: `server.log` in `directory`.
    pub const SERVER_FILE: &'static str = "server.log";
    /// The file the AI Players' log goes in: `ai-players.log` in `directory`.
    pub const AI_PLAYERS_FILE: &'static str = "ai-players.log";
}

impl Default for VerboseLogConfiguration {
    fn default() -> Self {
        Self {
            server: false,
            ai_players: false,
            directory: "logs".to_owned(),
            max_megabytes: 20,
            server_buffer_kilobytes: 64,
            ai_players_buffer_kilobytes: 256,
        }
    }
}

/// `empyrean.toml` -> `[ai_chat]`: AI Players answer real players through Claude. Off until a key
/// is given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiChatConfiguration {
    /// Whether AI Players answer real players.
    #[serde(rename = "Enabled")]
    pub enabled: bool,
    /// The Claude API key; empty reads `ANTHROPIC_API_KEY` from the environment.
    #[serde(rename = "ApiKey")]
    pub api_key: String,
    /// The Claude model.
    #[serde(rename = "Model")]
    pub model: String,
    /// A file whose text replaces the built-in lore and persona prompt; empty for the built-in.
    #[serde(rename = "PromptFile")]
    pub prompt_file: String,
    /// The fewest seconds between one real player's messages that are answered.
    #[serde(rename = "PerPlayerSeconds")]
    pub per_player_seconds: u32,
    /// Tokens a day (UTC) at most, counted as input tokens; 0 for no limit.
    #[serde(rename = "DailyTokenLimit")]
    pub daily_token_limit: u64,
    /// Whether AI Players overhear the Trade chat room and answer adverts by tell.
    #[serde(rename = "TradeChannel")]
    pub trade_channel: bool,
    /// A file whose text is added to every Advocate's briefing; empty for none.
    #[serde(rename = "AdvocateNotesFile")]
    pub advocate_notes_file: String,
    /// The wiki knowledge base directory (`kb`) Advocates draw on; empty for none.
    #[serde(rename = "WikiDir")]
    pub wiki_dir: String,
    /// Seconds on average between an AI fellow's remarks to its fellowship; 0 for none.
    #[serde(rename = "RemarkSeconds")]
    pub remark_seconds: u32,
}

impl Default for AiChatConfiguration {
    fn default() -> Self {
        Self {
            enabled: false,
            api_key: String::new(),
            model: "claude-haiku-5-5".to_owned(),
            prompt_file: String::new(),
            per_player_seconds: 3,
            daily_token_limit: 3_000_000,
            trade_channel: true,
            advocate_notes_file: String::new(),
            wiki_dir: String::new(),
            remark_seconds: 180,
        }
    }
}

/// `empyrean.toml` -> `[ai_players]`: how AI Players fill the world. Switched on and off with
/// `@aiplayers` (the `ai_players_enabled` property), not here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiPlayersConfiguration {
    /// Seconds an AI Player stays once no real player is near.
    #[serde(rename = "LeaveAfterSeconds")]
    pub leave_after_seconds: u32,
    /// Seconds after the last real player goes offline that every AI Player but the Advocates leaves.
    #[serde(rename = "LeaveWhenEmptySeconds")]
    pub leave_when_empty_seconds: u32,
    /// The most AI Players in the world at once.
    #[serde(rename = "MaxTotal")]
    pub max_total: u32,
    /// Past this many real players online, each one more takes one AI Player away.
    #[serde(rename = "FadeFromPlayers")]
    pub fade_from_players: u32,
    /// Town levels over the ones worked out from the land, as `Holtburg=5, Arwic=12`.
    #[serde(rename = "TownLevels")]
    pub town_levels: String,
    /// The most AI Players one real player may have following them.
    #[serde(rename = "MaxCompanions")]
    pub max_companions: u32,
    /// Minutes an AI Player far above a player escorts them, healing and buffing, before it goes home.
    #[serde(rename = "EscortMinutes")]
    pub escort_minutes: u32,
    /// Whether an Advocate stands in every major town at all times, from start-up.
    #[serde(rename = "Advocates")]
    pub advocates: bool,
    /// Whether real players may trade with AI Players.
    #[serde(rename = "TradeEnabled")]
    pub trade_enabled: bool,
    /// What an AI Player asks for its goods, in percent of their worth.
    #[serde(rename = "TradeSellPercent")]
    pub trade_sell_percent: u32,
    /// What an AI Player counts goods it takes for, in percent of their worth.
    #[serde(rename = "TradeBuyPercent")]
    pub trade_buy_percent: u32,
    /// What it counts an upgrade to its own gear for, in percent of its worth.
    #[serde(rename = "TradeUpgradePercent")]
    pub trade_upgrade_percent: u32,
    /// Advocates' posts over the ones worked out, as `Holtburg=42.1N 33.6E, Shoushi=33.5S 72.8E`.
    #[serde(rename = "AdvocatePosts")]
    pub advocate_posts: String,
    /// Whether an Advocate greets each real player by tell the first time they come near.
    #[serde(rename = "AdvocateGreeting")]
    pub advocate_greeting: bool,
    /// Minutes between an AI Player's turns in town and out hunting; 0 keeps each where it is.
    #[serde(rename = "TownHuntMinutes")]
    pub town_hunt_minutes: u32,
    /// The highest level an Advocate raises a real player to when asked; 0 for none.
    #[serde(rename = "AdvocateMaxGrantLevel")]
    pub advocate_max_grant_level: u32,
    /// The highest spell level an Advocate buffs a nearby player with when asked: 5 in starter
    /// towns, 6 in others, 7 in the hardest; 0 for none.
    #[serde(rename = "AdvocateMaxBuffLevel")]
    pub advocate_max_buff_level: u32,
}

impl Default for AiPlayersConfiguration {
    fn default() -> Self {
        Self {
            leave_after_seconds: 300,
            leave_when_empty_seconds: 60,
            max_total: 150,
            fade_from_players: 300,
            town_levels: String::new(),
            max_companions: 3,
            escort_minutes: 15,
            advocates: true,
            trade_enabled: true,
            trade_sell_percent: 130,
            trade_buy_percent: 50,
            trade_upgrade_percent: 70,
            advocate_posts: String::new(),
            advocate_greeting: true,
            town_hunt_minutes: 30,
            advocate_max_grant_level: 0,
            advocate_max_buff_level: 7,
        }
    }
}

/// `empyrean.toml` -> `[staged_battles]`: where `@battle` reads its battles.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StagedBattlesConfiguration {
    /// A file of battles, read again at each start, over the built-in ones. Empty for none.
    #[serde(rename = "PresetsFile")]
    pub presets_file: String,
}

/// `empyrean.toml` -> `[portal_storms]`: moving players out of a crowded landblock. Off by default,
/// on any era.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PortalStormConfiguration {
    /// How many players a landblock's surface holds before a storm brews. 0: no storms.
    #[serde(rename = "Threshold")]
    pub threshold: u32,
    /// How long a storm brews before it is imminent.
    #[serde(rename = "BrewSeconds")]
    pub brew_seconds: u32,
    /// How long a storm is imminent before it starts moving players.
    #[serde(rename = "ImminentSeconds")]
    pub imminent_seconds: u32,
}

/// `empyrean.toml` -> `[sudden_season]`: the December 1999 snow, served as winter Regions over the
/// world's data overlay. Off by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SuddenSeasonConfiguration {
    /// Serve the winter's Regions and snowfall; off, a world that served them serves its own again.
    #[serde(rename = "Winter")]
    pub winter: bool,
}

impl Default for PortalStormConfiguration {
    fn default() -> Self {
        Self {
            threshold: 0,
            brew_seconds: 60,
            imminent_seconds: 60,
        }
    }
}
