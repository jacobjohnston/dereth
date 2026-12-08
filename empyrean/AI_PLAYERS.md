# AI Players

Server-controlled characters that look and act like players: they fill towns near real players,
hunt the land around them, and buff real players who lack buffs. "AI" means rule-driven bots, not
language models. This is a local feature (`local/ai-players`), not for upstream.

## Rules

- AI Players log in only within 5 km of a real player, and log out when none is within 6 km for a
  while. A real player in a dungeon counts from where they last stood outdoors.
- Towns within range fill to their size tier (hub, town, outpost; TOML override) with AI Players
  of the town's level up to 20 levels above it.
- The wilderness holds at most 10 AI Players per 5 km, each soloing monsters of its own level.
  Hunters log in at the nearest town and walk out.
- A town AI Player keeps a day of its own, worked out from its name: two shops (inside, through
  the door), a townsperson, the lifestone, a portal (well back from it) and a sit, in its own
  order, a while at each. It walks in town and keeps off the buildings' walls. A real player
  talking to it, or asking it to wait or follow, pauses its day; it takes it up again after.
- About every 30 minutes (`town_hunt_minutes`) one in town that fights walks out to a hunting
  ground of its level near its town, and a hunter walks back to its town's day. Advocates stay.
- An AI Player speaks only when a real player talks to it and `[ai_chat]` is on with a Claude
  key; then it answers in character, and follows, waits or carries on when asked. Otherwise the
  server says it can't reply. None enters a dungeon unless it follows a real player in.
- A real player can recruit an AI Player into their fellowship. It follows them, into dungeons
  too, and fights beside them. One more than 10 levels above them only escorts: it follows
  without fighting and keeps them healed and buffed for 15 minutes (`escort_minutes`), then goes
  home, and won't escort them again while its journal remembers it.
- A real player has at most 3 AI Players with them (`max_companions`), following or in their
  fellowship. One following outside a fellowship lets go after 15 minutes in which its player
  neither moved 5 m nor spoke to it. An AI Player more than 10 levels above a player it is with
  gives its kills no treasure and its fellowship none of their experience.
- The server checks everything Claude answers: speech loses control characters, links and any
  leading `@` or `/` and is dropped if it holds a taboo word; at most 4 commands run; `follow`
  and `come_here` always mean the speaker; buffs and heals go only to a real player within 30 m;
  `attack` only on a live monster within 60 m that no one outside the company fights or has hurt;
  only its own player or fellows move one that is with someone. No player may spend more than a
  quarter of the day's tokens.
- Every hub and town of the era (not an outpost) has an Advocate at the world's top level at all
  times, from start-up (`[ai_players] advocates`, default on, and only with `[ai_chat]` on with a
  key: none stands where it can't answer), whether or not AI Players are on
  or anyone is near; one that is gone is replaced at the next director pass. Each is its own
  character, `~Advocate <name>`, the same in the same town every time. It cannot be hurt or
  fought, joins no fellowship, is moved by no command, never trades, and walks back the moment
  it is more than 25 m from its post; indoors or over 1 km off it logs out, and the next director
  pass logs it in at its post again. Each keeps its own landblock loaded, so about two
  dozen town landblocks stay loaded for the life of the server, but only a walking Advocate keeps
  it awake: with no real player near, its town goes dormant, the Advocate skips its turn, and
  tells still reach it and are answered. Its post is the operator's
  (`advocate_posts`), else one set in `towns.rs`, else beside a landmark of the town (a statue,
  well, fountain or shrine) within 150 m of its coordinate, else the middle of its shops' doors
  and lifestone; always outdoors, on walkable ground and at least 12 m from any portal. It shows
  on the radar as an Advocate. It wears a full armor set from a fixed list (`suit.rs`) in one
  palette and one shade on every piece, chosen from its name so it is the same every login.
  The first time a real player comes within 15 m it faces them,
  waves and greets them by tell, once a player each server run (`advocate_greeting`).
- An Advocate answers from a briefing it is given with every question, never by looking
  anything up: the server (its top level, the name marks, what AI Players do), the world (the
  towns, their portals, dungeons near them, the game's workings, the owner's notes in
  `advocate_notes_file`) and its own town (shops and wares, lifestone, portals, townsfolk and
  their tasks, portals and hunting round it, the nearest towns).
- AI Players pass reports (bugs, errors, abuse) to the administrators: admins online see each at
  once, and `@aiplayers reports` lists them.
- Monsters AI Players kill drop their usual loot (no rares). A hunter loots its own kills; a
  fellow leaves them for its fellowship. A corpse its killer can no longer loot is open to all.
- Town AI Players holding a caster who know buffs give real players nearby the buffs they lack.
- AI Players never run out of spell components, arrows, kits or mana.
- A real player can trade with an AI Player through the game's secure-trade window (`trade_enabled`).
  The server values everything and decides; Claude only talks and proposes. An AI Player counts
  coin and trade notes at face, goods at 50% of their value (`trade_buy_percent`), an upgrade to
  its own gear at 70% once a slot (`trade_upgrade_percent`), and nothing for what can't change
  hands or a vendor wouldn't buy (the trade goods its packs carry excepted); it asks 130% for
  its goods (`trade_sell_percent`), never sells what it wears, keeps a fifth of its coin
  allowance and its last 5 pack slots and 15% of its burden, and accepts only a deal that passes,
  after its partner has. Advocates never trade. Gifts are still turned away.
- AI Players leave alone any monster a real player is fighting or has hurt in the last 3 minutes,
  and keep their distance from real players.
- `@aiplayers on|off|status|list`, in game (Admin) and on the server console. Off logs every AI
  Player out but the Advocates; on logs them in one at a time, at most one every 5 seconds.
  Advocates are exempt from that pace, the cap (`max_total` doesn't count them), the fade, the
  spawn and keep radii and `leave_after_seconds`; only server shutdown, `advocates = false` or
  no AI chat logs them out. `status` reports them on their own line (`Advocates: 24 of 24 towns`). The
  switch is the server property `ai_players_enabled`, so it survives a restart.
- An AI Player's name starts with `~`, as an admin's starts with `+`, so players know it is a bot;
  an Advocate is `~Advocate <name>`. Every name lookup ignores the `~` and `+`
  (`player_manager::bare_name`: tells, friends, squelches, allegiance and house commands, admin
  commands by name), so `~Name` and `Name` are one character. An AI Player is never made or
  logged in under a name another account's character holds, ignoring case and the marker: a new
  build or an Advocate's name takes the next, and a login whose name another account holds is
  refused with a warning. An Advocate answers a say naming either word of its name ("Advocate,
  where is the smith?").
- AI Players count nowhere players are counted: the server list, the status ping and `/status`,
  the Dereth Network, `pop`, channel lists, friends, allegiances, the spell economy and the
  shutdown wait.

## Design

- **Identity.** AI Players are real characters on one account, `aiplayers`, which no client can
  log into. The pool is saved, so the same names come back. Names come from `names.txt`, about a
  thousand built from the 1999 creation screens' naming help for the three first heritages.
- **Session.** Each AI Player is a Player with a stub session: a `SessionData` whose id the
  transport does not know, so what is sent to it is dropped. The world's own tests log players in
  this way.
- **Director.** On the world thread every few seconds: gather real players outdoors, work out the
  towns and wilderness each one needs filled, and queue logins and log-offs. With no real player
  online, the AI Players take their turn once a second instead of every tick.
- **Brain.** Each AI Player reads the world directly and acts through the same handlers a
  client's messages reach (combat mode, attack, cast, use).
- **Landblocks.** An AI Player keeps only its own landblock awake, not the eight round it as a
  real player does, so a walking hunter's trail sleeps behind it. An Advocate standing still
  wakes none.
- **Settings.** `[ai_players]` in `empyrean.toml`: `leave_after_seconds` (300),
  `leave_when_empty_seconds` (60: that long after the last real player goes offline, every AI
  Player but the Advocates leaves), `max_total` (150),
  `fade_from_players` (300: past that many real players, each one more takes one AI Player away,
  one every 5 seconds, the farthest from real players first), `town_levels` and
  `town_hunt_minutes` (30; 0 keeps each AI Player in town or hunting).
- **Build.** A new AI Player is made by the `playtest-character` pipeline: a level, an archetype,
  its XP and credits spent, and gear rolled from the tier it hunts at. Spells are its trained
  schools up to what it casts reliably. `SpellComponentsRequired` off and `SafeSpellComponents` on.
- **Movement.** AI Players move as a client does, with the motion and position messages a client
  sends, so watchers see them walk and run. Routes come from `dereth-navigation`; indoors only
  into a shop or after a real player they follow. With the server's own movement on they behave
  as a client under it: the stop motion whenever they stop (and out of portal space), their
  reports carrying the server's movement stamps, and a closed door in their way worked as a client
  works it (`doors.rs`), stopped short of when it can't be. The server never moves an AI Player
  itself except as it logs in and as a death ends at its lifestone; every other trip is a portal
  it uses or a recall it casts (a unit test holds the code to that).
- **Levels.** The creatures of every outdoor landblock with their levels, from its encounters and
  generators, worked out as asked; town levels from the land around them, overridable in TOML.
- **Kills and deaths.** AI Player kills drop the monster's treasure but never a rare. AI Players
  drop nothing, take no vitae and gain no XP, and using a skill raises none of theirs; in a
  fellowship the experience of their kills is split as any fellow's, and their own share goes
  nowhere.

## Phases

0. Done. Branch, plan, `~` marker, `@aiplayers`, the switch, AI Players in at a town and out.
1. Done. Identity: account, names, random looks, archetype builds, gear, spells up to the level
   each casts nine times in ten, unlimited components and mana. Arrows and kits come with the
   hunters, who use them.
2. Done. Uncounted and unchanged: no vitae, no items dropped, no experience, no loot or rares from
   their kills, nothing spent of the spell economy or spell charge; trades (until phase 16), gifts,
   friends, fellowships and oaths turned away with a message; left out of channel lists.
3. Done. Movement: AI Players send a client's motion and position messages through the server's
   own handlers, along routes from the client's planner (`dereth-navigation`) on a thread of its
   own; trips longer than 180 m go in hops, and a body stopped by something replans. Town AI
   Players run errands at their town's own places, read from the world's spawns within 160 m:
   a shop most often (20 to 60 s there), the lifestone, a portal or townsfolk, never the same
   place twice running, on a spot no other AI Player stands on or heads for; a shop inside a
   building is visited at its door. One in twelve times idle they sit a while instead. They log
   in beside the lifestone, a portal or townsfolk rather than at the town's centre. A new area's
   first route takes seconds to plan (its map is built once); later ones take milliseconds.
4. Done. Level map: each outdoor landblock's creatures, from its encounters and outdoor
   generators (followed four deep), with their levels and chances, worked out as asked. A town's
   level is the median of the creatures in and next to its landblock (Holtburg 8, Arwic 15,
   Fort Tethana 100), unless `[ai_players] town_levels` sets it.
5. Done. Hunters: the director serves whichever is shorter, a town near a real player or the
   real player with the fewest hunters within 5 km (10 at most). A hunter's ground is a landblock
   with monsters within 5 km of the player and at least 150 m from every real player; its level is
   the ground's median monster level times 1.15, plus 3. It logs in at the nearest town, walks out,
   and takes on the nearest monster on its ground (within 70 m of the centre, up to 3 levels above
   itself, on awake land, not another hunter's, not within 40 m of a real player, not hurt by or
   fighting a real player) in melee, with its bow or with its best single-target war or void
   spell. It binds its wounds below 70% health out of a fight and 35% in one (its kits never run
   out), its arrows are topped up, and after a death it walks back from its lifestone. A real
   player no hunter could be placed near is passed over for two minutes.
6. Done. Town buffers: a town AI Player's buffs are its best spell of each kind it can cast on
   someone else (beneficial creature and life enchantments, not item ones). Every 5 seconds an
   idle one looks for the nearest real player within 60 m, outdoors, whom no other AI Player is
   buffing and who was not buffed in the last ten minutes, and who lacks some of them: none of
   that kind, a weaker one, or under five minutes left; a skill's buff only if the player trains
   the skill. It gives at most five, the ones the player wants most (their specialized skills,
   then trained skills, then attributes, then the rest), walking within 10 m, readying magic and
   casting one every 3 seconds, then goes back to its day. It reads the player's enchantments directly.
   Only a buffer holding a wand, staff or orb buffs, and it gives up on a player after 45 s.
7. Done. Loot: monsters AI Players kill drop their treasure (rares stay off). Between fights a
   hunter walks to each corpse of its kills and takes everything, 3 s a corpse. Should it die or
   log out first, the corpse opens to everyone at once.
8. Done. Fellows: a real player recruits an AI Player into their fellowship (it accepts when it is
   in the world and free; it never needs a popup). It drops what it was doing and follows the
   player who recruited it along the player's own path, a point every metre, stopping 4 m
   behind, so it goes where they went, indoors and into dungeons. When its player uses a portal
   it goes to that portal and uses it, through the server's own portal use as a client's Use
   does, so level limits and the portal's other asks apply; refused, it says so once with why
   ("I can't follow you through the Portal to Town Network. I need level 500 for the Portal to
   Town Network. Come and get me, or let me go.") and waits. Travel (`travel.rs`): more than 60 m
   from its player for 8 s, or back at its lifestone after its own death, it plans a journey to
   them with `routes.rs` (the shared `plan_journey` over the world's portal table, the land's
   regions and the recalls it knows) and travels it: walking, using each portal as above, and
   casting a recall (in magic mode, through the normal cast path) and waiting to be sent, a
   recall that fails twice left out and the way planned again. It plans again every 20 s while
   its player goes on more than 30 m, and on the way fights only what attacks it. After a death
   it tells the fellowship it is heading back ("Back on my feet at the lifestone. Heading your way
   now."), and once with them it follows again. With no way it says so once ("I can't find a way
   back to you from the Holtburg lifestone. Come and get me, or let me go.") and waits where it
   is, looking for a way again now and then and rejoining its player when they come within 60 m;
   stuck partway ("I'm stuck on my way to you, here in a dungeon. ...") likewise. Each such line
   is said once a stuck spell: again only after it has got on (8 m from where it said it, a
   portal or recall taken, or beside its player). Dying again starts it over from its lifestone.
   It never teleports to catch up. It fights the nearest monster within 35 m of its player that
   fights or was hurt by the fellowship and that no one outside it has hurt, as a hunter does
   (indoors closing in straight when no wall is in the way), and breaks off past 45 m. Its kills
   are its fellows' to loot at once. It stays while its player does, whatever the director's
   counts; when its player leaves the fellowship or logs out it follows the fellowship's leader
   if that is a real player, else logs out 5 s later.
9. Done. Talk, through Claude (`ai_players/chat.rs`, `[ai_chat]` in `empyrean.toml`: `enabled`,
   `api_key` or `ANTHROPIC_API_KEY`, `model` (default `claude-haiku-5-5`), `prompt_file`,
   `per_player_seconds`). An AI Player answers a tell (by tell), a say (aloud) that names it within
   say range, or that is said within 20 m of the one following the speaker, or within 6 m of the
   only one near with no other real player close, and a fellowship line that names it or comes from
   a fellowship with just one. Each question carries the lore and persona prompt (`chat_prompt.md`,
   built in; cached), the world's era, the AI Player's own sheet (heritage, level, best skills,
   what it wields), where it stands and what it is doing, who is speaking, and the conversation
   with them so far (phase 14). Claude answers a fixed JSON shape: what to say (split into lines since phase 16; 240 characters at
   most) and `none`, `follow`, `wait` (10 to 600 s) or `carry_on`. Asked to follow outside a
   fellowship it follows as a fellow does and fights what attacks the two of them, its kills open
   to everyone; told to carry on, or when its player logs out, it goes back to its day; in a
   dungeon or more than 1 km from home it logs out where it stands, as a player who stops playing. Questions go out on two threads of their own,
   16 at most waiting; a player's lines closer than `per_player_seconds` apart go unanswered.
   `@aiplayers status` counts replies and failures.
10. Done (packs filled from buckets since phase 16). Packs: an AI Player carries what a player of its level would, for trading later. Once
    its inventory loads after a login, a pack of fewer than 12 items (not counting worn gear) on a
    body under 70% of its burden is filled: pyreals (level times its square root, times 50, plus
    100), trade notes from level 40 (level squared times 30 pyreals' worth, largest first), and
    its loot tier's own death treasure rolled until it holds 12 items plus one per 8 levels (40 at
    most): spare weapons and armor, jewelry, gems, scrolls, potions, kits, salvage peas. Nothing
    goes past 85% of its burden, so it never slows. A level 15 carries a few pieces; a level 112
    about 56,000 pyreals, 376,000 in notes and some 25 pieces of loot. What it loots from kills is
    still destroyed, not kept.
11. Done. Commands and what an AI Player knows (`commands.rs`, `situation.rs`). Claude answers
    with what to say and a list of commands from one table (its guide in the prompt is made from
    the table, so a new command is one entry): `follow`, `stay`, `come_here`, `carry_on`,
    `go_home`, `attack` (a monster handle, `nearest` or `my_target`), `stance` (aggressive,
    defensive, passive), `stop_fighting`, `heal` (health, stamina or mana), `buff` (the five
    wanted most, `all`, or named kinds), `sit`, `stand`, `emote` and `leave_fellowship`. With
    every question the server sends the world as it stands: the AI Player's own stats (vitals,
    attributes, best skills) and abilities (what it can heal, how many buffs it knows and the
    eight the speaker lacks and wants most, how it fights, its stance); the speaker's stats, where
    they are and what attacks them; its fellowship's members; the monsters round it and the
    speaker (up to 12, each a handle `m1`... with level, health, distance and direction, whom it
    fights, and whether it is another player's fight); other players, portals, lifestones and
    shops near. The history keeps only what was said, not each report.
12. Done. Knowledge and Advocates. An ordinary AI Player knows Dereth as its experience (by level)
    allows: dungeons and rewards it hasn't seen only as rumour, unsure of the way, and it sends
    hard questions to an Advocate. Each starter town (Holtburg, Shoushi, Yaraq) near a real player
    has one Advocate (every major town since phase 15): an AI Player of level 60 to 90 at the town's centre, flagged an Advocate
    and wearing an Advocate's shield (`shieldadvocate3`, its weapons put away) while it plays the
    part, both taken away and its weapons wielded again when it logs out. It knows the game fully,
    asks before it spoils a quest, dungeon or reward, keeps its post (no following, fighting or
    fellowships) and can buff or heal. It doesn't count toward its town's size.
13. Done. Indoors and portals. Indoors a fellow walks routes the planner makes through the cells'
    doorways (to a monster, or back to its player off the player's path), every step inside a
    cell; with no way on foot to a monster it leaves it be a minute. Stuck 3 s without a metre
    gained it stops and finds another way; with no way to its player close by it says once where
    it is ("I can't find a way to you from here, south of you. Can you come back for me?") and
    waits 10 s before it tries again. Doors (`doors.rs`), each through the server's own use
    handlers from within the object's use radius, stepping up to the door first: a closed door it
    uses; a locked one it unlocks with a key it carries whose code fits, or picks with a lockpick
    when trained in Lockpick (five tries), then uses; a door that says it cannot be used (a lever
    door) it leaves to the lever whose activation target it is, walking to the lever and using
    it; a door that shut again is worked again. A locked door it can't open, or a lever door with
    no lever it can reach, it says once ("I'm stuck behind a locked door north of you and can't
    get through. Can you open it for me?") and waits there, coming through as soon as the way
    opens. Walking into a portal does nothing for an AI Player; a portal
    errand stands 5 to 9 m back; one found in a dungeon with no one to follow logs out; arrival
    spots inside a building are passed over. Only characters that train attacking magic or a
    weapon hunt (pure creature and life mages stay in town); a melee one puts a caster away, closes
    to the server's own melee range, and faces what it attacks.
14. Done. Talk as a cached conversation (`chat.rs`, `situation.rs`, `journal.rs`,
    `chat_legend.md`). The system prompt (persona, a legend for the server's lines, the commands'
    guide) is the same text for every AI Player and is cached an hour; the conversation's tail is
    cached as it grows. Each exchange is three turns, appended and never edited: the player's
    words alone (one line, 300 characters at most), a `system` turn of server facts the player
    can't fake, and Claude's answer as it came back, thinking blocks and all. A model that takes
    no `system` turns gets the facts inside the user's turn, in `<context>`. The facts are
    `key: value` lines (`now`, `world`, `me`, `me.now`, `can`, `them`, `them.now`, `party`,
    `foes`, `near`, `events`), each sent only when it changed (`world`, `me` and `them` once),
    rounded so small changes don't count: vitals to 10%, distances to 5 m. A first context in
    Holtburg is about 800 characters, a later one with nothing new a line. Monster handles stay
    with their monster for the whole conversation. Each AI Player keeps a journal of its last 40
    happenings (arriving in town or through a portal behind someone, reaching its hunting ground,
    kills, deaths and waking at its lifestone, binding wounds, looting, buffs and heals cast,
    fellowships joined and left, following and waiting, a real player dying near it), kills of one
    kind counted on one line; new entries go out as `events`, timed in minutes from the
    conversation's start. One question per AI Player and player is out at a time; past 12
    exchanges the oldest 6 are dropped and the next context is sent in full. A 429 or 529 stops
    all questions for the `retry-after` seconds (20 if not given). Tokens are counted (`@aiplayers
    status`: in, out, the share read from the cache), and `daily_token_limit` (3,000,000 a UTC
    day, counted as input tokens: cache writes 1.25, cache reads 0.1, output 5) stops answers
    until the next day.
15. Done. Safety, reports, Advocates everywhere, escorts (`commands.rs`, `chat.rs`,
    `reports.rs`, `escort.rs`, `advocates.rs`). Claude's answer is hostile input. Its `say` loses
    control characters and link-like words (`http://`, `https://`, `www.`), then every leading
    `@`, `/` and space (a say starting with `@` was run as a server command), keeps 240
    characters, and is dropped whole if the world's taboo table (the one character names are
    checked against) bans a word in it. Four commands at most run per answer. `follow` and
    `come_here` mean the speaker whatever they name; `heal` and `buff` reach only a real player
    within 30 m (an Advocate's within 15 m of its post); `attack` only a live, attackable creature
    within 60 m of the AI Player or the speaker that no player outside its company fights or has
    hurt. One that is following someone takes movement and fight commands only from that player or
    its fellows. A player has at most `max_companions` (3) AI Players following them or in their
    fellowship; past it `follow` is ignored and an invitation gets "is busy". A follower outside a
    fellowship lets go when its player has neither moved 5 m nor spoken to it for 15 minutes. One
    more than 10 levels above any real player it is with gives its kills no treasure and passes on
    none of their experience. No player spends more than a quarter of `daily_token_limit` a day;
    past it they get the "doesn't answer" line while others are still answered.
    Reports: the `report` command files the AI Player's name, the player's name, where the player
    stands (map coordinates, or the cell indoors) and the text (cleaned as speech, 300
    characters), three per player per ten minutes, the same text once an hour. The last 200 are
    kept and each is appended as a JSON line to `ai-reports.jsonl` in the server's working
    directory (read back at first use; marks read and cleared are lines there too). Every admin
    online gets `[AI Player report] <player> via <bot>: <text>`; `@aiplayers reports` lists the
    unread (20 at most, with time and place) and marks them read, `reports all` the last 20,
    `reports clear` empties the queue, and `status` counts the unread. The server files its own,
    once a day each: the key refused (401, 403), the day's tokens spent, 5 failures in a row.
    Advocates and ordinary AI Players are told to report bugs and abuse; the journal notes
    `reported a problem for <player>`.
    Advocates: one in every hub and town of the era (not outposts), at the world's top level
    (always present since phase 16). While playing the part it is invincible and not attackable, so monsters
    neither target nor hurt it; it is never added to a fellowship (refused in the fellowship code
    itself); `follow`, `come_here`, `attack`, `go_home`, `stance` and `leave_fellowship` do
    nothing. One more than 25 m from its post walks back and its journal notes `went back to its
    post`; one indoors or over 1 km off logs out, to be logged in at its post again. `advocates::is` names one, for when trading opens.
    Escorts: an AI Player more than 10 levels above a real player it starts following (`follow`,
    or a fellowship invite) escorts them, if it holds a caster, can heal others or knows a buff
    for others, isn't an Advocate, the player is under `max_companions`, and its journal doesn't
    still hold an escort of them (written when the escort starts, so quitting early and asking
    again doesn't work; another AI Player may escort them at once). Otherwise the request is
    ignored, and its `can` line says `escort: no (<why>)`; when it may, `escort: yes, <N> min,
    heals and buffs only`. An escort follows with its stance passive and picks no fights;
    `attack` and `stance` are ignored. Every 3 s: health under 60% gets its best Heal Other,
    stamina under 40% Revitalize, mana under 30% Mana Boost, else a round of five wanted buffs if
    the last ended a minute ago. `me.now` says it is escorting and how many minutes are left.
    After `escort_minutes` (15), on `carry_on`, `go_home` or `leave_fellowship`, when its player
    logs out or leaves the fellowship, it waves, leaves the fellowship and goes back to its day
    (logging out in a dungeon or over 1 km from home);
    the journal notes `escorted <player> for <N> min`. An escort starting by invitation while no
    one can talk sends the player a system line saying what it will do. An AI Player far above
    a player never takes `attack` from them.
16. Done. Trading, packs by bucket, the Trade room, standing Advocates and long replies
    (`trade.rs`, `packs.rs`, `advocates.rs`, `chat.rs`, hooks in `player_trade.rs` and the
    Trade chat room).
    **Valuation.** An item's worth is a pyreal stack's size, else its `Value` (already the whole
    stack's in this port). Received, coin and notes count 100%; an item that can't go through
    the window (attuned, a pet out, a container with contents) or that a vendor wouldn't buy (not
    sellable, retained, worth nothing) counts 0%, except the trade goods the buckets name (keys,
    scarabs, tapers: players' own currency, and Sturdy Iron and Steel Keys are unsellable to
    vendors); an upgrade counts 70%: a weapon of a skill it trains (a caster if it trains a magic
    school), or armor, clothing or jewelry, whose wield requirements it meets and whose value
    beats what it wears in those slots, one per slot until it next restocks; anything else 50%.
    Given, coin and notes go at face and goods at 130% rounded up; for sale is what sits in its
    pack, can change hands and is worth something, never worn gear or containers. Bonded only
    keeps an item on death (Platinum Scarabs are bonded), so it trades. **The rule:** a deal
    passes when what it counts received is at least what it asks for what it gives, what it gives
    is for sale, any coin it pays leaves at least 20% of its bucket's allowance (`pyreals max +
    notes max`), and goods taken leave it under 85% of its burden and 5 free main-pack slots. A
    gift of coin always passes; a gift of goods needs the room. Since a bot pays at most 99% and
    asks at least 101%, nothing bought from one and sold to another makes value (unit-tested).
    **Mechanics.** A player opens a trade as with anyone; an AI Player takes part when trading is
    on and it is in the world, placed, alive, not fighting and not trading, else "is busy and
    can't trade right now"; an Advocate, or any with trading off, gets "is an AI Player and can't
    trade". ACE's flow is unchanged. While a window is open it holds still facing its partner and
    closes it after 3 minutes, when the partner is more than 20 m off, or when a fight starts.
    Each change (an item added, a reset, a decline, an acceptance) has it look again: with its
    side holding no goods and no offer from Claude, it puts in coin for the goods it counts
    (largest notes first, then pyreals, split off its stacks; none past its reserve or room), and
    it accepts when the deal passes and its partner has accepted first. Its side is driven through
    the trade and split handlers a client's messages reach, called directly, since those messages
    are queued to the next tick and its side must see what each step did. On completion the
    journal notes `sold X for N pyreals to P`, `bought ...` or `traded ...`, and it wields an
    upgrade it bought through the normal wield handler (what it took off stays in its pack for
    sale). **No faucet.** Its pack is not filled again for 6 hours of world time after a trade
    (kept per character in memory, so a restart forgets it), nor while it holds more than twice
    its allowance in coin and notes; a fill tops coin up only to the bucket's draw, never past
    what it holds, and clears its bought slots. **In conversation.** `stock` (up to 15 things it
    sells, handles `s1`..., asking prices) goes out while a window with the speaker is open or when
    their line speaks of trading; `trade` (their side with handles `t1`..., worth and what each
    counts for, its side, the totals, the verdict: `fair`, `they are short by N`, `I can't pay
    that much`, `my pack is full`, `<item> counts for nothing to me`) while a window is open.
    Commands, anyone's to give: `trade_open` (only beside the speaker), `trade_offer` (stock
    handles and pyreals; the window drops nothing but by a reset of both sides, so an offer that
    takes something out resets the window and the player puts theirs back), `trade_accept` (only
    when the rule passes) and `trade_cancel`.
    **Packs by bucket.** A pack is filled from one table (`packs.rs`), seeded per character so it
    is repeatable: pyreals, then notes, then the bucket's trade goods (looked up by name in the
    world's weenies once per era; a name the world lacks is skipped), then jewelry, gems, scrolls,
    consumables (heal kits, potions and food, mana stones, lockpicks, spell components), weapons
    (one in four a caster, any weapon kind) and armor, rolled by the loot factory at the bucket's
    tier (capped at the world's highest; the 1999 rules roll none, so coin and goods only). A kind
    stops at the first item that would pass 85% of its burden. The allowance (bucket pyreals max
    plus notes max) replaces the old `level * isqrt(level) * 50 + 100`.

    | Levels | Tier | Pyreals | Notes worth | Weapons | Armor | Jewelry | Gems | Scrolls | Consumables |
    |---|---|---|---|---|---|---|---|---|---|
    | 1-9 | 1 | 500-2,000 | 0 | 1 | 1 | 0 | 1 | 1 | 3 |
    | 10-19 | 1 | 2,000-6,000 | 0 | 1 | 2 | 1 | 2 | 2 | 4 |
    | 20-39 | 2 | 6,000-15,000 | 0-25,000 | 2 | 2 | 1 | 3 | 3 | 5 |
    | 40-59 | 3 | 15,000-30,000 | 50,000-100,000 | 2 | 3 | 2 | 4 | 3 | 5 |
    | 60-79 | 4 | 20,000-40,000 | 150,000-300,000 | 2 | 3 | 2 | 4 | 4 | 6 |
    | 80-99 | 5 | 25,000-50,000 | 300,000-600,000 | 3 | 4 | 3 | 5 | 4 | 6 |
    | 100-125 | 6 | 30,000-60,000 | 600,000-1,200,000 | 3 | 4 | 3 | 6 | 5 | 6 |
    | 126-179 | 7 | 40,000-80,000 | 1,200,000-2,500,000 | 3 | 5 | 4 | 6 | 5 | 6 |
    | 180 and up | 8 | 50,000-100,000 | 2,500,000-5,000,000 | 4 | 5 | 4 | 8 | 6 | 6 |

    | Levels | Sturdy Iron Key | Scarabs | Prismatic Taper | Other |
    |---|---|---|---|---|
    | 1-9 | 0 | Lead 5-15 | 0 | - |
    | 10-19 | 0-1 | Lead 10-20; Iron 5-10 | 0 | - |
    | 20-39 | 1-2 | Iron 10-20; Copper 5-15 | 0-20 | - |
    | 40-59 | 2-4 | Copper 10-20; Silver 5-15 | 20-50 | - |
    | 60-79 | 3-6 | Silver 10-20; Gold 5-15 | 30-60 | Sturdy Steel Key 0-1 |
    | 80-99 | 4-8 | Gold 10-20; Pyreal 3-10 | 40-80 | Sturdy Steel Key 0-2 |
    | 100-125 | 5-10 | Pyreal 5-15; Platinum 3-10 | 50-100 | Sturdy Steel Key 1-3 |
    | 126-179 | 6-12 | Platinum 5-15; Diamond 1-5 | 50-100 | Sturdy Steel Key 1-3; Mana Forge Key 0-1 |
    | 180 and up | 8-15 | Platinum 10-20; Diamond 3-8 | 50-100 | Sturdy Steel Key 2-4; Mana Forge Key 0-2 |

    Every name is in the End of Retail world. A level 15 carries about 16 things (5,600 pyreals,
    a weapon, two armor pieces, an amulet, two gems, two scrolls of level II-III, kits and
    potions, a Sturdy Iron Key and scarabs); a level 108 about 49 (53,000 pyreals, 960,000 in
    notes, scrolls of level VII and the like, eight Sturdy Iron Keys, three Sturdy Steel Keys,
    100 Prismatic Tapers, Pyreal and Platinum Scarabs).
    **The Trade room** (`[ai_chat] trade_channel`, needs Claude). A real player's line in the
    Trade room, after its broadcast, is read by the server: with no trade intent (wts, wtb, wtt,
    sell, buy, trade, looking for, lf, anyone have or got, for sale, pc) nothing happens. At most
    one advert per player every 120 s and one of all every 20 s is looked at. One AI Player is
    picked with no question asked: of those that could trade now and follow or escort no one
    (never an Advocate), for a buyer the one whose wares best match the advert's words of 4
    letters or more and its aliases (sik, ssk, mfk, mmd, scarab, taper, note), the nearest on
    ties, and none when nothing matches; for a seller the nearest with coin above its reserve.
    Its question is an ordinary one with that player on the `trade` channel (`now` says it was
    overheard), with `stock` and an `ad` line (`they want Sturdy Iron Key: you have 4, asking 33
    each`, or `they are selling (unseen): ...`); `me.now` gives its town, map coordinates and the
    nearest lifestone, portal or shop. The answer goes by tell; an empty `say` sends nothing (and
    no "doesn't answer" line, even on a failure); no command runs. It counts in the token budgets.
    **Advocates stand.** `[ai_players] advocates` (default on), with AI chat available (`[ai_chat]`
    on with a key, or Claude's stand-in in tests), keeps one Advocate in every hub and
    town of the era from the first ticks after start-up, all missing ones in one pass, replacing
    any that is gone, independent of `ai_players_enabled`, real players' whereabouts, the login
    pace, the cap, the fade and `leave_after_seconds`. Each town's Advocate is its own character on
    the AI Players' account, `Advocate <one word>`: a single-word name from the name library picked
    by a seed from the town's name, the next one when another account holds it (ignoring case and
    `~`) or another town has it; found by name at start-up, or built at the world's top level. The
    ordinary pool never takes a character named `Advocate ...`. Its flag and shield stay with it;
    whatever it held in its hands is put in its pack. At each login it is dressed in its suit
    (`suit.rs`): one of ten full sets whose pieces the world has, in a palette every piece takes and
    one shade, picked by a hash of its name; anything else on its armor locations is destroyed and
    the suit made unenchanted from base classes, and nothing is made when it is already on. In the test kit Advocates are off unless a
    test turns them on (`advocates_override`), so other tests don't load two dozen towns.
    **Long replies.** Claude's `say` stays one string; the server splits it into chat lines of at
    most 200 characters, at sentence ends first, then clause marks, then spaces (never inside a
    word), and keeps at most 3 lines for an ordinary AI Player and 5 for an Advocate (1 on the
    trade channel), cutting at the last whole line. The taboo check runs on the whole reply and
    the speech cleaning on each line, so no line starts with `@` or `/`. The first line goes at
    once, each other 1.5 s after the last (a queue on the AI Player, said in the tick, dropped if
    it logs out or the player goes offline). `max_tokens` stays 1024 (five lines are about 300
    tokens).
17. **Advocates who know.** Each Advocate's request carries two more `system` blocks after the
    shared prompt, each cached an hour (with the automatic breakpoint, the API's four): a
    briefing on the server and world, one text for every Advocate, and one on its town
    (`knowledge.rs`). Both are built once from the world's data and kept, sorted and free of
    times, so the cache holds; an ordinary AI Player gets neither. The server part reads the
    era, `get_max_level`, the name marks (`+` staff, `~` AI Player) and the `[ai_players]`
    numbers; the world part lists every town of the era (coordinates, size, level, the creature
    levels round it), each hub's and town's own portals (those nearly every town has summed up
    in a line) with destination and level limits, the three nearest dungeon portals out in the
    land within 2 km of each town, `advocate_reference.md` (how the game works, for the owner to
    review) and the `[ai_chat] advocate_notes_file`. The town part, measured from the post: each
    vendor with the kinds and a few names of its shop stock, distance and compass point and
    whether indoors; the lifestone; the town's portals; up to 16 townsfolk within 200 m with the
    opening words of their use emote and the most experience any emote awards, largest first;
    portals out in the land within 3 km; creature levels by compass point in rings of 1, 2 and
    3 km; the five nearest towns and whether a portal here goes there. A portal's destination is
    a town (within 500 m), a building, a dungeon (a landblock flat at zero with cells and no
    buildings), or the land at a coordinate. End of Retail sizes: the world 13,200 characters,
    Holtburg 6,700, Yaraq 7,900; the first question builds them in about 0.3-0.4 s on the world
    thread. The `them` line marks a staff speaker `staff`. The prompt has Advocates answer from
    the briefing, never send anyone to another Advocate, say so when it doesn't cover something
    and offer a report, and invent no features; the line that sent players to an Advocate is
    for ordinary adventurers only. **Posts** are worked out once per town, as the Rules say;
    in End of Retail 22 of 24 stand by a landmark (the towns' statues, and wells), Arwic and
    Tufa at the middle of their shops and lifestone. **Radar**: `make` sets the Advocate radar
    blip and `AdvocateState`, as wearing an Advocate's shield does in ACE (`AdvocateItem.OnWield`),
    and sends the blip to everyone near when it changes; `unmake` clears them. **Greeting**: an
    Advocate faces a real player who first comes within 15 m, waves and sends a tell, a line of
    `advocate_greetings.txt` (never the one it used last) with its name and town filled in, and
    notes `greeted <player>` in its journal, so the conversation that follows knows. No API call.
    The `aiplayers` account is made only when there is someone to log in (an existing one is
    found at the first tick).
18. **Advocates who look things up.** `[ai_chat] wiki_dir` names a knowledge base made from the
    ACCPP wiki export by its `tools/build_kb.py` (`passages.jsonl`: plain-text passages of at
    most about 900 characters, each with title, section, kind, era and the page's redirect
    titles; `towns.json`: each town's quests and nearby dungeons). `wiki.rs` loads it on its
    own thread when the first Advocate is made (until then, and when unset, there is none),
    keeps the passages of the world's era (`launch` and `any` at launch, `2005` from
    Infiltration, `eor` at the end of retail) and indexes them for BM25 (lowercase words,
    apostrophes kept inside them, stop words dropped, title and alias words three times; a page
    the question names in full counts more, its facts line most). End of Retail: 93,327
    passages, about 75 MB, 0.8 s to load, a search well under a millisecond. When a player asks
    an Advocate something (three words or more, or a `?`; a line under five words is searched
    with the player's previous one), up to 3 passages not yet sent in the conversation, at most
    2,200 characters, go last in the question's context as `wiki:`, each `[Title - Section]
    text`; they stay with the conversation like any other section. The legend has Advocates use
    them as their own knowledge. Ordinary AI Players never get them. The town block ends with
    the town's quests (up to 30: level, most experience, type) and dungeons (up to 20:
    coordinates, level limits) of the era; a block built before the knowledge base loaded gets
    them added once, then stays as it is. Holtburg's block grows from 6,660 to about 9,280
    characters. The town's quests are listed by level.
    - Quests by level: the index also keeps every quest of the era (446 at End of Retail) by its
      least level (the first number of the wiki's level text, 1 for `None`), each with its
      town's place: the town table's, else coordinates its wiki page ties to it (after its own
      name, `Coordinates:`, `located ... at`, `town at`, `around`, its Lifestones section, or
      opening the page; only Hoshino Towns 2 and 3 have none). An Advocate's `find_quests`
      (level and town optional, else the speaker's) comes back as `quests:`: up to 12 the
      speaker is level for, by how far below the level they are (a share of it) plus distance
      (20 km counting as much as a trivial quest), leaving out those their registry says they
      can't do now.
19. Done. Fixes and fellowship controls (`lfg.rs`, `spells.rs`, `selfbuff.rs`, `control.rs`).
    - LFG: a real player's line in the LFG room is answered by tell by one AI Player in no group
      or fellowship, nearest their level within 10 (one answer every 20 s, one per player every
      90 s); it may offer to come along, and the player invites it.
    - A fellowship line naming no one, with several AI Players in it: each hears it and does any
      command in it; the nearest answers the talk, the others only when asked something.
    - Ammunition and components without end: a bow, crossbow or atlatl always has its kind ready
      (from the pack, else a stack of the plainest made), topped up to a full stack; spell
      components are off for every AI Player at login.
    - Doors: an AI Player works one when asked (`open_door`), and a shop's on its way in or out.
22. Done. Town life (`schedule.rs`): each town AI Player keeps a day from its name (FNV-1a seed):
    two shops in different buildings, a townsperson, the lifestone, a portal and a sit, shuffled,
    40 to 120 s a shop, 45 to 120 s a sit, a new order each round. A shop indoors: it walks to the
    door (the outdoor route is cut there), opens it as a player uses a door, walks in by the
    planner's indoor route to within 2.5 m of the shopkeeper, appraises them, stays, and walks back
    out to where it stood at the door; lost inside a minute, it logs out there. Within 180 m
    of its town's centre an AI Player walks (3.12 m/s, the walk motion) rather than runs; fights
    and fellows run. Town walks are planned on a second route map that keeps 0.8 m more from
    walls, ending at a clear spot within 5 m of the goal (the ordinary map where that finds no
    way); a body stuck for 3 s backs off 1.2 m to one side before it replans. A tell or a say to
    it stops it, turns it to the speaker within 30 m and holds its day 30 s from the last line;
    `stay`, `follow`, trades and buffing hold it too, and a step it was walking to is set off
    again after. Every `town_hunt_minutes` (the first within one and a half periods of login) one
    that fights, between things and outdoors, takes a ground of its level within 1.5 km of its
    town (none above its level plus 3) and walks out; a hunter, out of a fight with nothing to
    loot, walks back to its town's day. Advocates and fellows never change over.
    - An Advocate asked about spells is given the world's own player spells nearest the question,
      by family (school, levels, what it does), and names only those.
    - Self-buffing: a fighter (hunter or fellow) free a moment buffs itself as a player of its
      build would: its best standard (numbered or Incantation) self spell of each kind it lacks
      (a skill's only if it trains the skill), Impenetrability on each armor piece, the banes
      too from level 60, and the item spells for its weapon. It takes up a caster (from its pack,
      else a plain one) and puts its weapon away meanwhile, casts every 3 s, and stops if
      attacked; it looks again every minute and buffs when three or more are missing.
    - Fellowship modes, as pet and follower bars have them: `aggressive`, `defensive` (the
      usual), `assist` (only what its player is fighting), `heal` (the most hurt below 65%
      health healed, stamina or mana below 30% restored, the company's buffs topped up every two
      minutes; it fights only what attacks it) and `passive`; and orders `attack` (what its
      player is fighting), `follow`, `stay`, `come`. Said alone or after its name, by tell, say or
      fellowship line, to an AI Player in the speaker's company, these are done at once on the
      server, without Claude (and with chat off), with a short answer. Claude can set them too
      (`stance`).
    - Remarks (`remarks.rs`): an AI Player in a real player's fellowship now and then says a
      line to it unasked about what just happened: a kill of a monster at or above its level or
      five of a kind, a portal or a dungeon, its player's new level, a death or a close call
      (below 25% health, its own or its player's). Claude is asked with a short cue as the next
      exchange of its conversation with its player, so the cached prompt and conversation are
      reused; the answer is one line on the fellowship channel and its commands are ignored. The
      gaps are random, half of `[ai_chat] remark_seconds` (180) and an exponential wait for the
      rest; two AI Players of a fellowship keep 30 s apart; none while its player has spoken to
      an AI Player in the last minute or is waiting on an answer. Nothing is asked when nothing
      happened in the last two minutes, chat is off, Claude is paused, or the day's tokens are
      spent; remarks count against the day's tokens and the player's share.
20. Done. Dereth's client extensions (`extensions.rs`; the messages in
    `docs/networking/messages/12-admin-and-misc.md` section 6).
    - Handshake: before entering the world a Dereth client names the extensions it knows
      (Py `0x59500000`, after its Py version); the server keeps those it has (`ai_fellows`, `advocate_offers`) on the session
      and answers with them. A retail client sends nothing and is sent nothing new.
    - `@aifellow [name|all] [mode]` (any player): alone it lists the AI Players with them and
      their modes; with a mode it sets one's or all's. A player sets the mode of those following
      them, a fellowship's leader that of those in it. An `ai_fellows` client is sent the list
      (Py `0x0002`) whenever it changes, so it can show and set each one's mode.
    - An Advocate may offer the speaker a waypoint (`waypoint`: map coordinates or a town, and a
      label) or a journal note (`journal`: a title and the note). The player is asked in the
      Yes/No dialog; on yes an `advocate_offers` client is sent Py `0x0003` or `0x0004`, any other
      the same as a chat line.
21. Tests and soak runs with AI Players on.

## Load

Two load runs, by hand, in release (`ai_players_load`, `ai_players_hunter_load` in the test kit;
the commands are in their docs). The world's tick has 16.7 ms at 60 a second. Measured on an
18-core Mac, End of Retail content.

Town AI Players only, spread over all 33 towns:

| AI Players | tick avg | tick p95 | landblocks | memory |
|---|---|---|---|---|
| 50 | 1.3 ms | 2.4 ms | 318 | 1.1 GB |
| 300 | 1.4 ms | 2.3 ms | 352 | 1.2 GB |

299 stand-in players spread as far apart as the land allows (none farther than 1.9 km from one),
towns and hunters filled round them, each cap played two minutes at real speed. Bots waking their
whole 3x3 (before) and only their own landblock (after):

| cap | hunters | tick avg | tick p95 | worst | landblocks | memory |
|---|---|---|---|---|---|---|
| 100, before | 79 | 3.5 ms | 6.6 ms | 39 ms | 955 | 1.8 GB |
| 200, before | 158 | 10.5 ms | 15.6 ms | 107 ms | 1,889 | 2.4 GB |
| 300, before | 234 | 13.8 ms | 20.4 ms | 439 ms | 2,530 | 2.9 GB |
| 200, after | 159 | 4.6 ms | 9.4 ms | 91 ms | 1,368 | 2.2 GB |
| 300, after | 239 | 10.4 ms | 16.5 ms | 127 ms | 2,290 | 2.7 GB |

The cost follows the landblocks loaded, and most of those are hunters' trails out of town. The
stand-ins load no landblocks of their own; 299 real players would. Filling a hundred at once
costs a few ticks of 30 to 70 ms (each new AI Player is built on the world thread). The route
planner runs on up to four threads and answers about eight routes a second.

## Open

- The 1999 Launch world's loot rolls make no weapons or jewellery, so it needs its own gear.
  The 2005 world needs checking. Both cap at level 126. End of Retail comes first.
- New AI Players are built on the world thread (20 to 30 ms each in release).
- Trading: the 6-hour restock gate is in memory and a restart forgets it. Item worth is the
  weenie's `Value`, so Sturdy Iron Keys (25) and Sturdy Steel Keys (150) are priced far below what
  players paid for them. An offer that takes something out of the window resets both sides (ACE
  has no single removal). `trade_open` needs the speaker within the use radius; the AI Player does
  not walk over. Claude's haggling has run only against the stand-in.
- `an_ai_player_knows_its_surroundings_and_takes_commands` depends on the global random sequence:
  with a different one its fellow stood beside the second drudge in melee mode without swinging.
  Packs are now filled under their own seed so it no longer shifts the sequence; the stall itself
  is not understood.
- Life magic's harm spells (Harm Other) did no damage to monsters when cast by an AI Player in
  tests; pure life mages don't hunt meanwhile. Doors are not obstacles to the route planner.
- Journeys the planner offers that an AI Player can't travel are taken as no way: hand-backs (an
  NPC's token, as out of the Academy), drops off ledges, and recalls by item or command. A route
  never crosses a dungeon with monsters, though it may end in one and take its portals. A recall
  is offered whenever the spell is known; a dungeon that forbids recalls costs two failed casts
  before the way is planned without it.
- Fellows don't buff their fellowship unasked.
- The 1999 Launch world's loot rules roll no death treasure, so its AI Players carry coin only.
- Talk has run against the live Claude API only by hand (the tests use a stand-in); the cached
  conversation protocol (mid-conversation `system` turns, hour-long prompt cache) has not been
  tried against it yet. The token limit's day is UTC, not the server's own time zone. Players
  can still make an AI Player say odd things within the speech filter (phase 15). Several players
  together can still spend the day's tokens, a quarter each.
