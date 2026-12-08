# AI Players: making them feel like players

An analysis of what would make talking to and playing beside AI Players feel more natural, what
each idea costs, and how the system stays safe. It follows `AI_PLAYERS.md`, which records what is
built. Nothing here is built unless it says so.

Costs are per use, in input-token equivalents (a normal reply today is roughly 400 to 650).
"Free" means server-side only, with no API call.

## Where it feels artificial today

1. **Replies land all at once, instantly.** A two-sentence reply appears a second after you
   speak, mid-fight or not. People type, pause, and answer tersely when busy.
2. **Bots only ever react.** They never notice you, greet you, warn you, or comment on what just
   happened unless you speak first.
3. **Every bot is the same person.** One persona prompt; they differ only by name, level and
   skills. Nobody is gruff, shy, boastful or funny.
4. **They forget you.** A conversation is dropped after ten quiet minutes and the journal lives
   only while the bot is logged in. The archer you hunted with yesterday has never met you.
5. **They agree to nearly everything.** Follow, wait, buff, attack: always yes. Real players are
   busy, wary of strangers, or want something back.
6. **Knowledge is whatever the model remembers.** Even Advocates answer from Claude's general
   memory of Asheron's Call, not from this world's data, so directions, quest steps and "where
   should I hunt?" can be wrong.
7. **Addressing is brittle.** You must name the bot, be followed by it, or stand alone beside it.
   "Everyone hold up" to three companions reaches one of them or none.
8. **A second line is lost.** If you send two lines quickly the second is dropped by the rate
   limit, so the bot seems to ignore half of what you said.

## Ideas, by area

### A. Timing and body language (all free)

| Idea | What changes |
|---|---|
| Typing delay | Hold a reply for about 1 s plus 1 s per 30 characters, and split replies over 120 characters into two lines. |
| Face the speaker | Turn toward whoever addressed it, and stop walking while it answers (not while fighting). |
| Reflex gestures | Wave back at a wave, bow to a bow, nod when it accepts an order. No API call: the server matches the emote. |
| Terse when busy | In a fight the reply is delayed to the next lull, and the context says so, so the model answers in a few words. |
| Line coalescing | Lines from one player within 2 s are sent as one question instead of dropping the second. Saves tokens too. |

### B. Who is being spoken to

| Idea | Cost | Notes |
|---|---|---|
| Sticky conversation | Free | After a reply, your next say within 30 s and 15 m is for the same bot without its name. |
| Group orders | 1 call per bot, or 1 "squad" call | "Everyone follow me" in fellowship chat reaches every companion. A squad call answers once and applies the commands to all, with one bot speaking. |
| Selection as address | Free | If the client's selected target is known to the server at the time of a say, that bot is addressed. Needs checking against what the client sends. |
| Open questions | About 500 | One nearby bot may answer an unaddressed question in local chat ("anyone know where the smith is?"). Needs a hard budget: one per player per 10 minutes, nearest bot only, off by default. |

### C. Initiative: bots that speak first

This is the largest step toward "alive" and the largest risk for cost and annoyance, so every
item needs a budget and an off switch.

| Idea | Cost | Budget |
|---|---|---|
| Companion remarks | About 250 (a tiny event prompt, no history) | Only bots following you. At most one every 2 minutes. Triggers: you nearly died, a hard kill, it is badly hurt, it lost you. |
| Calls for help | Same | A companion below 25% health asks for a heal once per fight. |
| Recognition | Free | A bot that knows you (see memory) waves or nods when you pass. |
| Advocate welcome | About 300, once per character ever | An Advocate sends one tell to a brand-new character arriving in its town. |

### D. Identity and memory

| Idea | Cost | Why it matters |
|---|---|---|
| Personality seeds | About 20 tokens once per conversation | Each bot gets a fixed temperament, a speech habit, a goal and a home town, derived from its character id, sent in its `me` line. Highest impact for the price. |
| Relationship record | About 30 tokens once per conversation | Per bot and player, saved to disk: times met, last seen where and when, things done together (hunted, traded, died), kept from the journal. "Back for more drudges?" |
| Notes it writes itself | 10 to 20 output tokens when used | An optional `remember` field in the answer (80 characters) lets the model keep up to three facts about you: what you like to be called, that you prefer it passive. |
| Attitude | Free | A score per pair that rises when you heal it or trade fairly and falls when you drag monsters onto it or try to cheat it. One word in the context (friendly, neutral, wary). Drives refusals. |
| Play sessions | Free | A bot plays for a few hours, logs off, and returns at similar times of day, so the town has regulars. |

### E. Knowing this world, not just "Asheron's Call"

| Idea | Cost | Notes |
|---|---|---|
| `lookup` command | A second call only when used (about 500) | The model asks the server for facts and answers on the second pass. Kinds: where to hunt at a level (the level map), the nearest shop of a type, portals and where they lead, the way to a town. |
| Lore and quest search for Advocates | Same, plus up to 300 tokens of snippets | A keyword index over the world pack's own text: what NPCs say, quest dialogue, in-game books. This turns Advocate answers from "what the model recalls" into what this server's data says, per era. The biggest quality lever for Advocates. |
| Honest uncertainty | Free | Already in the prompt for ordinary bots. With `lookup`, an Advocate can say "let me check" and be right. |

### F. Behaving like a party member (all free once set)

| Idea | What it does |
|---|---|
| Standing orders | "Keep me healed", "rebuff me when they drop", "assist me", "stay passive unless I'm hit". Set once by a command, run by the server with no further API calls. |
| Declining | Server rules decide when a bot says no: mid-fight, attitude wary, level too far apart, already following someone, about to log off. The model only words the refusal. |
| Positioning | Ranged and casters hang back, melee stands off your flank, nobody stands in a doorway; a waiting bot sits after a minute and stands when you move. |
| Wants | A companion may ask for something reasonable in return over time (a share of loot it can use), tied to the trade valuation. |

### G. A world that looks inhabited (free)

Town bots trade gestures with each other, stand in pairs at shops, use the lifestone, and buff
one another now and then. None of it needs the API: it is scripted body language that makes the
town read as occupied when nobody is talking.

### H. Seeing how it is going

- `@aiplayers chatlog`: the last replies with tokens, delay and any command the server blocked.
- A small set of scripted conversations that can be replayed against the live API on demand, to
  tune the prompt and catch regressions (a few cents a run).
- Players can already tell an Advocate that a bot said something wrong; it reaches the report
  queue.

## What I would build first

| Order | Item | Why |
|---|---|---|
| 1 | Personality seeds | Near-zero cost, every conversation improves. |
| 2 | Typing delay, facing, reflex gestures, line coalescing | Free, and fixes the most visible tells. |
| 3 | Relationship record and attitude | Bots that remember you, and the basis for declining and for fair trade. |
| 4 | Standing orders | The companion behaviours people actually ask for, with no ongoing cost. |
| 5 | `lookup` with world data, then lore search for Advocates | Makes answers true for this server. |
| 6 | Budgeted companion remarks | Initiative, once cost and tone are proven on the items above. |

## Safety model

The rule: **the model only proposes; the server decides.** Anything a reply can cause is checked
by server code as if the reply were written by the player who is talking to the bot.

| Risk | Defence |
|---|---|
| Talking a bot into running a server command | A reply can never start with `@` or `/`; control characters and links are stripped; replies go only to the speaker's channel. |
| Faking server facts in chat | Server facts travel in a separate system message; the player's words are a user message; the legend tells the model to ignore look-alikes. |
| Using bots to grief others | `follow` and `come_here` work only for the speaker; `heal` and `buff` only on players near the bot; `attack` only on monsters nobody else is fighting. |
| Farming with strong bots | A companion more than 10 levels above its player earns no loot and passes on no experience. At most 3 companions per player. Idle followers let go after 15 minutes. |
| Burning the token budget | 3 s between a player's lines, one question in flight per pair, a daily total, and a quarter of it at most for any one player. Rate-limit replies pause all chat. |
| Luring or killing Advocates | They accept no movement or combat orders, cannot be added to a fellowship by any path, cannot be damaged, and are sent back if found away from their post. |
| Offensive output | The length cap, the prompt's rules, and the game's own taboo word list where the world has one. |
| Report spam | 3 reports per player per 10 minutes, duplicates dropped, queue capped at 200. |
| Unfair trades | Value is computed by the server; the model can only ask the server to accept, and the server accepts only a deal that passes (below). |

Left open on purpose: a determined player can still coax odd in-character sentences out of a bot,
and a bot will describe what is near it (other players within 45 m, as a radar would show).

## Trade: design

**Principle:** a bot trades when it comes out at least even by its own measure, and the player
gets what they asked for. The model never judges value.

- **Worth.** An item is worth its own `Value` times its stack; pyreals and trade notes are worth
  their face.
- **Want.** How much of that worth the bot counts when receiving: coin and notes 100%; an item it
  can wield that beats what it wears 90%; other loot it could sell on 50%; nothing for items it
  cannot pass on (attuned, bonded, worthless).
- **Ask.** What it charges for its own goods: 130% of worth. Worn gear is not for sale, and it
  keeps a reserve of coin.
- **The rule.** A deal passes when what the bot counts as received is at least what it asks for
  what it gives. Buying from a bot is therefore a pyreal sink, selling to one pays less than face,
  and there is no loop that makes value from nothing against vendors or other bots.
- **No faucet.** A bot's pack is not refilled just because it sold out: it restocks at most every
  few hours, and never while it holds more coin than its level's allowance.
- **Mechanics.** The game's own secure-trade window, with the bot's side driven by the server
  through the same handlers a client uses. Without the Claude key it still works as "sell to the
  bot": put items in and it offers coin.
- **In conversation.** While a trade is open the context carries what is on each side and the
  server's verdict (fair, or short by how much), so the bot can haggle in words while the numbers
  stay fixed. Commands: offer items or coin, accept, cancel.
- **Advocates never trade.**
