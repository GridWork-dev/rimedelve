//! Every string-table key the UI code uses, as a constant, so that each key is spelled in one place
//! and a program can compare the list with `en.txt`. Keep one `pub const NAME: &str = "key";` per
//! line for that. A constant named `*_PREFIX`, whose value ends in a dot, stands for every key
//! under it (such as the enemies the rules file names). `ARG_*` and `FALLBACK_*` constants are not
//! keys.

pub const ROLE_GUARD: &str = "role.guard";
pub const ROLE_SCOUT: &str = "role.scout";
pub const ROLE_TORCHBEARER: &str = "role.torchbearer";
/// Enemy names are `enemy.<name from the rules file, lower case>`.
pub const ENEMY_PREFIX: &str = "enemy.";
pub const ENEMY_UNKNOWN: &str = "enemy.unknown";

pub const MSG_ATTACKED: &str = "msg.attacked";
pub const MSG_ENEMY_DIED: &str = "msg.enemy_died";
pub const MSG_ENEMY_NOTICED: &str = "msg.enemy_noticed";
pub const MSG_ENEMY_AIMED: &str = "msg.enemy_aimed";
pub const MSG_AIM_BROKEN: &str = "msg.aim_broken";
pub const MSG_PARTY_HIT_ENEMY: &str = "msg.party_hit_enemy";
pub const MSG_PARTY_HIT_SHOT: &str = "msg.party_hit_shot";
pub const MSG_PARTY_HIT_COLD: &str = "msg.party_hit_cold";
pub const MSG_MEMBER_DOWN: &str = "msg.member_down";
pub const MSG_TORCH_OUT: &str = "msg.torch_out";
pub const MSG_CLIMBED_OUT: &str = "msg.climbed_out";
pub const MSG_PARTY_FREEZES: &str = "msg.party_freezes";
pub const MSG_THERMAL_DENIED_TORCH: &str = "msg.thermal_denied_torch";
pub const MSG_THERMAL_DENIED_SCOUT: &str = "msg.thermal_denied_scout";

pub const MSG_CLIMB_DENIED: &str = "msg.climb_denied";

pub const ROLE_GUARD_SHORT: &str = "role.guard.short";
pub const ROLE_SCOUT_SHORT: &str = "role.scout.short";
pub const ROLE_TORCHBEARER_SHORT: &str = "role.torchbearer.short";

pub const HUD_TORCH: &str = "hud.torch";
pub const HUD_TICK: &str = "hud.tick";
pub const HUD_HASH: &str = "hud.hash";
pub const HUD_FLAG_THERMAL: &str = "hud.flag.thermal";
pub const HUD_FLAG_VOLUNTEERS: &str = "hud.flag.volunteers";
pub const HUD_FLAG_EXTRACTED: &str = "hud.flag.extracted";
pub const HUD_FLAG_FROZEN: &str = "hud.flag.frozen";
pub const HUD_STEPS: &str = "hud.steps";
pub const HUD_STEPS_NONE: &str = "hud.steps.none";
pub const HUD_MEMBER_COMPACT: &str = "hud.member.compact";
pub const HUD_BUTTON_MENU: &str = "hud.button.menu";
pub const HUD_BUTTON_LOG: &str = "hud.button.log";
pub const HUD_BUTTON_THERMAL: &str = "hud.button.thermal";
pub const HUD_HOME: &str = "hud.home";
pub const HUD_MEMBER: &str = "hud.member";
pub const HUD_MEMBER_DOWN: &str = "hud.member.down";
pub const COUNT_WORKERS: &str = "count.workers";

// The ruin descent's player lines: the thaw line and its denials, the world's messages, the
// frozen-party count, the context buttons, the Extraction panel and the Rescue prompt.
pub const THAW_DOOR: &str = "thaw.door";
pub const THAW_ICE_BLOCK: &str = "thaw.ice_block";
pub const THAW_PARTY: &str = "thaw.party";
pub const ITEM_FUEL_CACHE: &str = "item.fuel_cache";
pub const ITEM_RELIC: &str = "item.relic";
pub const MSG_THAW_HINT: &str = "msg.thaw_hint";
pub const MSG_THAW_DENIED_TORCH: &str = "msg.thaw_denied_torch";
pub const MSG_THAW_DENIED_NOTHING: &str = "msg.thaw_denied_nothing";
pub const MSG_STAIRS: &str = "msg.stairs";
pub const MSG_DOOR_SEALED: &str = "msg.door_sealed";
pub const MSG_DOOR_MELTED: &str = "msg.door_melted";
pub const MSG_WATER_FROZE: &str = "msg.water_froze";
pub const MSG_WATER_THAWED: &str = "msg.water_thawed";
pub const MSG_ICE_BLOCK_MELTED: &str = "msg.ice_block_melted";
pub const MSG_PARTY_THAWED: &str = "msg.party_thawed";
pub const MSG_BOILER_CUT: &str = "msg.boiler_cut";
pub const MSG_PICKED_UP: &str = "msg.picked_up";
pub const MSG_HAUL_FULL: &str = "msg.haul_full";
pub const MSG_RECOVERED: &str = "msg.recovered";
pub const HUD_FROZEN: &str = "hud.frozen";
pub const HUD_BUTTON_CLIMB: &str = "hud.button.climb";
pub const HUD_BUTTON_THAW: &str = "hud.button.thaw";
pub const HUD_BUTTON_RESCUE: &str = "hud.button.rescue";
pub const EXTRACTION_TITLE: &str = "extraction.title";
pub const EXTRACTION_STEPS: &str = "extraction.steps";
pub const EXTRACTION_AT_ENTRANCE: &str = "extraction.at_entrance";
pub const EXTRACTION_NO_WAY: &str = "extraction.no_way";
pub const EXTRACTION_FUEL: &str = "extraction.fuel";
pub const EXTRACTION_RELICS: &str = "extraction.relics";
pub const EXTRACTION_EMPTY: &str = "extraction.empty";
pub const EXTRACTION_CLIMB: &str = "extraction.climb";
pub const EXTRACTION_STAY: &str = "extraction.stay";
pub const RESCUE_TITLE: &str = "rescue.title";
pub const RESCUE_FOUND: &str = "rescue.found";
pub const RESCUE_PRICE: &str = "rescue.price";
pub const RESCUE_SKIP_FREE: &str = "rescue.skip_free";
pub const RESCUE_COST_WORKERS: &str = "rescue.cost.workers";
pub const RESCUE_COST_DESCENTS: &str = "rescue.cost.descents";
pub const RESCUE_SKIP: &str = "rescue.skip";
pub const RESCUE_THAW: &str = "rescue.thaw";

pub const PANEL_PARTY: &str = "panel.party";
pub const PANEL_LOG: &str = "panel.log";

// Names of the arguments the tables' placeholders take (not keys).
pub const ARG_KIND: &str = "kind";
pub const ARG_MEMBER: &str = "member";
pub const ARG_DAMAGE: &str = "damage";
pub const ARG_LEFT: &str = "left";
pub const ARG_N: &str = "n";
pub const ARG_TOTAL: &str = "total";
pub const ARG_ROLE: &str = "role";
pub const ARG_WARMTH: &str = "warmth";
pub const ARG_MAX: &str = "max";
pub const ARG_HASH: &str = "hash";
// The ruin descent's arguments.
pub const ARG_KEY: &str = "key";
pub const ARG_WHAT: &str = "what";
pub const ARG_ITEM: &str = "item";
pub const ARG_PRICE: &str = "price";
pub const ARG_TORCH: &str = "torch";
pub const ARG_FLOOR: &str = "floor";

// What shows when a table has no text for a name (not keys).
pub const FALLBACK_UNKNOWN: &str = "?";
pub const FALLBACK_ENEMY: &str = "enemy";
/// The key the thaw line names when the caller does not pass the one the player bound to `Thaw`:
/// `f`, the default key and the letter for a thaw in command scripts.
pub const FALLBACK_THAW_KEY: &str = "f";

pub const MENU_TITLE: &str = "menu.title";
pub const MENU_RESUME: &str = "menu.resume";
pub const MENU_QUIT: &str = "menu.quit";
pub const PROMPT_QUIT_TITLE: &str = "prompt.quit.title";
pub const PROMPT_QUIT_BODY: &str = "prompt.quit.body";
pub const PROMPT_YES: &str = "prompt.yes";
pub const PROMPT_NO: &str = "prompt.no";
pub const LOG_EMPTY: &str = "log.empty";
pub const HINT_LIST: &str = "hint.list";

// The settings panel, the key panel and the key conflict prompt.
pub const MENU_SETTINGS: &str = "menu.settings";
pub const SETTINGS_TITLE: &str = "settings.title";
pub const SETTINGS_TEXTSIZE_AUTO: &str = "settings.textsize.auto";
pub const SETTINGS_TEXTSIZE_FIXED: &str = "settings.textsize.fixed";
pub const SETTINGS_KEYS: &str = "settings.keys";
pub const SETTINGS_BACK: &str = "settings.back";
pub const KEYS_TITLE: &str = "keys.title";
pub const KEYS_ROW: &str = "keys.row";
pub const KEYS_ROW_CAPTURE: &str = "keys.row.capture";
pub const KEYS_RESET: &str = "keys.reset";
pub const KEYS_BACK: &str = "keys.back";
pub const KEYS_ACTION_MOVE_UP: &str = "keys.action.move_up";
pub const KEYS_ACTION_MOVE_UP_RIGHT: &str = "keys.action.move_up_right";
pub const KEYS_ACTION_MOVE_RIGHT: &str = "keys.action.move_right";
pub const KEYS_ACTION_MOVE_DOWN_RIGHT: &str = "keys.action.move_down_right";
pub const KEYS_ACTION_MOVE_DOWN: &str = "keys.action.move_down";
pub const KEYS_ACTION_MOVE_DOWN_LEFT: &str = "keys.action.move_down_left";
pub const KEYS_ACTION_MOVE_LEFT: &str = "keys.action.move_left";
pub const KEYS_ACTION_MOVE_UP_LEFT: &str = "keys.action.move_up_left";
pub const KEYS_ACTION_WAIT: &str = "keys.action.wait";
pub const KEYS_ACTION_THERMAL: &str = "keys.action.thermal";
pub const KEYS_ACTION_CLIMB: &str = "keys.action.climb";
pub const KEYS_ACTION_THAW: &str = "keys.action.thaw";
pub const KEYS_ACTION_ZOOM_IN: &str = "keys.action.zoom_in";
pub const KEYS_ACTION_ZOOM_OUT: &str = "keys.action.zoom_out";
pub const KEYS_ACTION_OPEN_MENU: &str = "keys.action.open_menu";
pub const KEYCAP_SPACE: &str = "keycap.space";
pub const KEYCAP_UP: &str = "keycap.up";
pub const KEYCAP_DOWN: &str = "keycap.down";
pub const KEYCAP_LEFT: &str = "keycap.left";
pub const KEYCAP_RIGHT: &str = "keycap.right";
pub const KEYCAP_ESC: &str = "keycap.esc";
pub const KEYCAP_ENTER: &str = "keycap.enter";
pub const KEYCAP_TAB: &str = "keycap.tab";
pub const KEYCAP_BACKSPACE: &str = "keycap.backspace";
pub const KEYCAP_DELETE: &str = "keycap.delete";
pub const KEYCAP_INSERT: &str = "keycap.insert";
pub const KEYCAP_HOME: &str = "keycap.home";
pub const KEYCAP_END: &str = "keycap.end";
pub const KEYCAP_PAGE_UP: &str = "keycap.pageup";
pub const KEYCAP_PAGE_DOWN: &str = "keycap.pagedown";
pub const KEYCAP_NUMPAD: &str = "keycap.numpad";
pub const CONFLICT_TITLE: &str = "conflict.title";
pub const CONFLICT_BODY: &str = "conflict.body";
pub const CONFLICT_BODY_FIXED: &str = "conflict.body.fixed";
pub const CONFLICT_SWAP: &str = "conflict.swap";
pub const CONFLICT_KEEP: &str = "conflict.keep";

// Names of the arguments the settings panels' placeholders take (not keys).
pub const ARG_ACTION: &str = "action";
pub const ARG_KEYS: &str = "keys";

// The page's words about the browser: shown in the DOM by `rimedelve_client`'s `web_reason.rs`. The
// reason and advice keys are `page.reason.<code>` and `page.advice.<code>` for each reason of that
// module, the code written with underscores.
pub const PAGE_HEADLINE: &str = "page.headline";
pub const PAGE_SUPPORT: &str = "page.support";
pub const PAGE_TOUCH: &str = "page.touch";
pub const PAGE_START_FAILED: &str = "page.start_failed";
pub const PAGE_CRASHED: &str = "page.crashed";
pub const PAGE_GPU_TIMEOUT: &str = "page.gpu_timeout";
pub const PAGE_REASON_PREFIX: &str = "page.reason.";
pub const PAGE_ADVICE_PREFIX: &str = "page.advice.";
