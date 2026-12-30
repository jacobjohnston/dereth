//! AI Players log in near a real player and out when switched off, and keep to their rules. Not
//! ACE.

#[cfg(feature = "real-content")]
mod real {
    use crate::support::real_content_bot::real::*;
    use empyrean_entity::enums::{MagicSchool, ShareType, SkillAdvancementClass, XpType};
    use empyrean_entity::Vector2;
    use empyrean_world::ai_players::{self, Stage};
    use empyrean_world::entity::position_extensions;
    use empyrean_world::managers::player_manager;
    use empyrean_world::world_objects::player_xp::grant_xp;
    use empyrean_world::world_objects::{
        corpse, creature_equipment, player, player_character, player_death, player_fellowship,
        player_inventory, player_location, player_trade,
    };
    use std::time::Duration;

    const HOLTBURG: (f64, f64) = (42.28, 33.31);

    /// Whether `b` is one of Holtburg's town AI Players, in the world: not an Advocate, a hunter
    /// or another town's (the towns round Holtburg fill with it).
    fn in_holtburg_now(b: &ai_players::Bot) -> bool {
        b.stage == Stage::InWorld
            && b.placed
            && !b.advocate
            && b.hunt.is_none()
            && ai_players::towns::TOWNS
                .get(b.town)
                .is_some_and(|t| t.name == "Holtburg")
    }

    /// Holtburg's town AI Players in the world.
    fn in_the_world(l: &Loop) -> Vec<ObjectGuid> {
        l.ts.world
            .ai_players
            .bots
            .iter()
            .filter(|(_, b)| in_holtburg_now(b))
            .map(|(id, _)| ObjectGuid::new(*id))
            .collect()
    }

    /// A real player standing outdoors in Holtburg, AI Players switched on, and the one of them in
    /// town nearest the player (they arrive all through it).
    fn holtburg_with_a_bot() -> (Loop, ObjectGuid) {
        let (l, bot, _) = holtburg_with_a_bot_from_the_academy();
        (l, bot)
    }

    /// As [`holtburg_with_a_bot`], with where the character entered the world (the Academy, a
    /// dungeon).
    fn holtburg_with_a_bot_from_the_academy() -> (Loop, ObjectGuid, Position) {
        let (mut l, academy) = in_holtburg();
        // A few, as a quiet evening: a test wanting more raises the cap.
        l.ts.world.ai_players.max_total_override = Some(3);
        ai_players::set_enabled(&mut l.ts.world, true);
        assert!(
            l.ts.run_until(60.0, |ts| {
                ts.world.ai_players.bots.values().any(in_holtburg_now)
            }),
            "an AI Player logs in: {:?}",
            ai_players::describe(&l.ts.world)
        );
        l.advance(2.0);
        let me = ai_players::walk::global(&l.location());
        let from_me = |l: &Loop, b: ObjectGuid| {
            let at = ai_players::walk::global(&l.location_of(b));
            dereth_primitives::num::math::hypotf(at[0] - me[0], at[1] - me[1])
        };
        let bot = in_the_world(&l)
            .into_iter()
            .min_by(|a, b| from_me(&l, *a).total_cmp(&from_me(&l, *b)))
            .expect("one in town");
        within_reach(&mut l, bot);
        (l, bot, academy)
    }

    /// A real player outdoors in Holtburg, AI Players still off; and where they entered the world.
    fn in_holtburg() -> (Loop, Position) {
        let mut l = create_character(&[44, 6, 21, 22, 24]);
        l.enter_world();
        let academy = l.location();
        #[allow(clippy::cast_possible_truncation)]
        let mut holtburg =
            Position::from_map_coordinates(Vector2::new(HOLTBURG.1 as f32, HOLTBURG.0 as f32));
        position_extensions::adjust_map_coords(&mut l.ts.world, &mut holtburg).expect("a spot");
        player_location::teleport(&mut l.ts.world, l.g, &holtburg, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(1.0);
        assert!(!l.location().indoors(), "outdoors in Holtburg");
        (l, academy)
    }

    /// The Advocates in the world: (town, name, character), by town.
    fn advocates_now(w: &empyrean_world::World) -> Vec<(usize, String, u32)> {
        let mut out: Vec<(usize, String, u32)> = w
            .ai_players
            .bots
            .iter()
            .filter(|(_, b)| b.advocate && b.stage == Stage::InWorld && b.placed)
            .map(|(id, b)| {
                (
                    b.town,
                    player::player_name(w, ObjectGuid::new(*id)).unwrap_or_default(),
                    *id,
                )
            })
            .collect();
        out.sort();
        out
    }

    /// Advocate `g`'s armor: each piece's class, palette and shade, sorted, and how many things
    /// it has.
    fn suit_now(w: &empyrean_world::World, g: ObjectGuid) -> (Vec<(u32, Option<i32>, u64)>, usize) {
        let mut pieces: Vec<(u32, Option<i32>, u64)> = ai_players::suit::worn(w, g)
            .into_iter()
            .filter_map(|i| w.objects.get(i))
            .map(|o| {
                let shade = o
                    .biota
                    .get_property(empyrean_entity::enums::PropertyFloat::Shade)
                    .unwrap_or(-1.0);
                (
                    o.biota.weenie_class_id,
                    o.palette_template(),
                    shade.to_bits(),
                )
            })
            .collect();
        pieces.sort_unstable();
        (pieces, player_inventory::get_all_possessions(w, g).len())
    }

    /// Advocate `g` wears its own suit, one set in one palette and shade, on every armor
    /// location, its shield still on and its radar colour its own.
    fn dressed(w: &empyrean_world::World, g: ObjectGuid) {
        let name = player::player_name(w, g).expect("named");
        let name = player_manager::bare_name(&name);
        let suit = ai_players::suit::choose(w, name).expect("a suit");
        let (pieces, _) = suit_now(w, g);
        let mut want: Vec<u32> = suit
            .set
            .classes
            .iter()
            .map(|c| u32::try_from(c.0).expect("a class"))
            .collect();
        want.sort_unstable();
        let mut classes: Vec<u32> = pieces.iter().map(|p| p.0).collect();
        classes.sort_unstable();
        assert_eq!(classes, want, "{name} wears its {} set", suit.set.name);
        assert!(
            pieces
                .iter()
                .all(|p| p.1 == Some(suit.palette) && p.2 == suit.shade.to_bits()),
            "{name}: one palette and shade {pieces:?}"
        );
        let covered = ai_players::suit::worn(w, g)
            .into_iter()
            .filter_map(|i| w.objects.get(i)?.current_wielded_location())
            .fold(0, |a, at| a | at.0);
        assert_eq!(
            covered & ai_players::suit::LOCATIONS,
            ai_players::suit::LOCATIONS,
            "{name}: every armor location"
        );
        assert!(
            creature_equipment::get_equipped_shield(w, g).is_some(),
            "{name}: its shield"
        );
        assert_eq!(
            w.objects.get(g).and_then(|o| o.radar_color()),
            Some(empyrean_entity::enums::RadarColor::Advocate),
            "{name}: its radar colour"
        );
    }

    /// Advocates stand from start-up in every major town of the era, one each and none at an
    /// outpost, with AI Players off and no real player near; they outlast `leave_after_seconds`;
    /// each is `~Advocate <one word>`, the same character in the same town after a restart; a
    /// tell by either form of its name and a say starting `Advocate,` reach it; ordinary logins
    /// never take an Advocate's character; and `advocates = false` removes them.
    #[test]
    fn advocates_stand_in_every_major_town_from_start_up() {
        let mut l = create_character(&[44, 6, 21, 22, 24]);
        l.enter_world();
        let me = l.g;
        // A real player already holds the name Holtburg's Advocate would take: it takes the next.
        let holtburg = ai_players::towns::TOWNS
            .iter()
            .position(|t| t.name == "Holtburg")
            .expect("Holtburg");
        l.advance(1.0);
        let first = ai_players::advocates::names(&l.ts.world)
            .into_iter()
            .find(|(t, _)| *t == holtburg)
            .map(|(_, n)| n)
            .expect("a name");
        let mine = player_manager::find_by_name(
            &l.ts.world,
            &player::player_name(&l.ts.world, me).expect("named"),
        )
        .0
        .expect("the player");
        l.ts.world
            .player_manager
            .player_names
            .insert(player_manager::OrdinalIgnoreCase(first.clone()), mine);

        // With no AI chat, none stands.
        l.ts.world.ai_players.advocates_override = Some(true);
        l.advance(10.0);
        assert!(
            l.ts.world.ai_players.bots.values().all(|b| !b.advocate),
            "no Advocate without AI chat"
        );
        scripted(&mut l.ts.world);
        let towns: Vec<usize> = ai_players::towns::of(&l.ts.world)
            .into_iter()
            .filter(|(i, _)| ai_players::advocates::posted(&l.ts.world, *i))
            .map(|(i, _)| i)
            .collect();
        let all_in = |ts: &mut TestServer| advocates_now(&ts.world).len() == towns.len();
        assert!(
            l.ts.run_until(60.0, all_in),
            "{:?}",
            ai_players::describe(&l.ts.world)
        );
        let posted = advocates_now(&l.ts.world);
        println!("Advocates: {posted:?}");
        for t in &towns {
            assert_eq!(
                posted.iter().filter(|(x, _, _)| x == t).count(),
                1,
                "one in {t}"
            );
        }
        assert!(!ai_players::enabled(&l.ts.world), "AI Players are off");
        assert!(
            l.ts.world.ai_players.bots.values().all(|b| b.advocate),
            "no ordinary AI Player"
        );
        for (t, name, _) in &posted {
            let rest = name
                .strip_prefix("~Advocate ")
                .unwrap_or_else(|| panic!("{name}"));
            assert!(!rest.is_empty() && !rest.contains(' '), "{name}");
            if *t == holtburg {
                assert_ne!(format!("~{first}"), *name, "the held name was passed over");
            }
        }
        // Each dressed in its own suit; among them at least three looks.
        let stocked = |ts: &mut TestServer| {
            ts.world
                .ai_players
                .bots
                .values()
                .filter(|b| b.advocate && b.stocked)
                .count()
                == towns.len()
        };
        assert!(l.ts.run_until(30.0, stocked), "all stocked");
        let mut suits = Vec::new();
        for (_, _, g) in &posted {
            let g = ObjectGuid::new(*g);
            dressed(&l.ts.world, g);
            suits.push(suit_now(&l.ts.world, g));
        }
        let looks: std::collections::BTreeSet<(&str, i32)> =
            ai_players::advocates::names(&l.ts.world)
                .iter()
                .filter_map(|(_, n)| ai_players::suit::choose(&l.ts.world, n))
                .map(|s| (s.set.name, s.palette))
                .collect();
        assert!(looks.len() >= 3, "{looks:?}");

        // Nobody near for longer than `leave_after_seconds`: still there.
        l.advance(330.0);
        assert_eq!(advocates_now(&l.ts.world).len(), towns.len(), "they stay");

        // Restarted: the same characters in the same towns, none made.
        let made = |w: &empyrean_world::World| {
            w.player_manager
                .offline_players
                .keys()
                .chain(w.player_manager.online_players.keys())
                .filter(|g| ai_players::is_ai_player(w, **g))
                .count()
        };
        l.ts.world.ai_players.advocates_override = Some(false);
        assert!(
            l.ts.run_until(30.0, |ts| ts.world.ai_players.bots.is_empty()),
            "they leave"
        );
        l.advance(10.0);
        let before = made(&l.ts.world);
        l.ts.world.ai_players.advocates_override = Some(true);
        assert!(l.ts.run_until(60.0, all_in));
        assert_eq!(advocates_now(&l.ts.world), posted, "the same Advocates");
        assert_eq!(made(&l.ts.world), before, "no new characters");
        // The same suits, nothing made.
        assert!(l.ts.run_until(30.0, stocked), "all stocked again");
        for ((_, _, g), was) in posted.iter().zip(&suits) {
            assert_eq!(
                suit_now(&l.ts.world, ObjectGuid::new(*g)),
                *was,
                "the same suit"
            );
        }
        // Every usable set goes on whole, and its own suit back leaves nothing behind.
        let g = ObjectGuid::new(posted[0].2);
        for (set, palettes) in ai_players::suit::usable(&l.ts.world) {
            let suit = ai_players::suit::Suit {
                set,
                palette: palettes[0],
                shade: 0.5,
            };
            ai_players::suit::dress_in(&mut l.ts.world, g, &suit);
            let (pieces, _) = suit_now(&l.ts.world, g);
            assert_eq!(pieces.len(), set.classes.len(), "all of {}", set.name);
            assert!(
                pieces.iter().all(|p| p.1 == Some(palettes[0])),
                "{}",
                set.name
            );
        }
        ai_players::suit::dress(&mut l.ts.world, g);
        assert_eq!(suit_now(&l.ts.world, g), suits[0], "its own suit again");

        // Reached by tell under either form of its name, and by a say starting `Advocate,`.
        let asked = scripted(&mut l.ts.world);
        let (_, name, adv) = posted
            .iter()
            .find(|(t, _, _)| *t == holtburg)
            .cloned()
            .expect("Holtburg's");
        let adv = ObjectGuid::new(adv);
        for target in [
            name.clone(),
            name.trim_start_matches(ai_players::MARKER).to_owned(),
        ] {
            let mark = l.mark();
            l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
                message: "hello there".into(),
                target_name: target.clone(),
            });
            answered(&mut l);
            let tells = l.since::<dereth_protocol::comms::CommunicationHearDirectSpeech>(mark);
            assert!(
                tells.iter().any(|t| t.sender_id.0 == adv.full()),
                "a tell to {target}"
            );
        }
        let at = ai_players::walk::global(&l.location_of(adv));
        let here = ai_players::walk::ground_at(&l.ts.world, at[0] + 3.0, at[1], 0.0);
        player_location::teleport(&mut l.ts.world, me, &here, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(2.0);
        let mark = l.mark();
        l.action(&dereth_protocol::comms::CommunicationTalk {
            message: "Advocate, where is the smith?".into(),
        });
        answered(&mut l);
        let said = l.since::<dereth_protocol::comms::CommunicationHearSpeech>(mark);
        assert!(
            said.iter().any(|t| t.sender_id.0 == adv.full()),
            "the say reached it"
        );
        assert!(!context_of(&asked, "where is the smith").is_empty());

        // Ordinary AI Players, switched on: never an Advocate's character, and marked.
        ai_players::set_enabled(&mut l.ts.world, true);
        assert!(l.ts.run_until(60.0, |ts| ts
            .world
            .ai_players
            .bots
            .values()
            .any(|b| !b.advocate && b.stage == Stage::InWorld)));
        for (id, b) in &l.ts.world.ai_players.bots {
            if b.stage != Stage::InWorld {
                continue;
            }
            let n = player::player_name(&l.ts.world, ObjectGuid::new(*id)).unwrap_or_default();
            assert!(n.starts_with(ai_players::MARKER), "{n}");
            assert_eq!(n.starts_with("~Advocate "), b.advocate, "{n}");
        }

        // AI chat gone: they leave; ordinary AI Players stay.
        l.ts.world.ai_players.chat_backend = None;
        l.ts.world.ai_players.chat = None;
        assert!(l.ts.run_until(30.0, |ts| ts
            .world
            .ai_players
            .bots
            .values()
            .all(|b| !b.advocate)));
        assert!(l.ts.world.ai_players.bots.values().any(|b| !b.advocate));
    }

    /// AI Player `bot` no more than 10 levels above the player, so it follows and fights rather
    /// than escorts.
    fn within_reach(l: &mut Loop, bot: ObjectGuid) {
        let w = &mut l.ts.world;
        let mine = w.objects.get(l.g).and_then(|o| o.level()).unwrap_or(1);
        if let Some(o) = w.objects.get_mut(bot) {
            if o.level().is_some_and(|x| x > mine + 10) {
                o.set_property(empyrean_entity::enums::PropertyInt::Level, mine + 10);
            }
        }
    }

    fn told(l: &Loop, mark: usize, text: &str) -> bool {
        l.since::<CommunicationTextboxString>(mark)
            .iter()
            .any(|m| m.text.contains(text))
    }

    #[test]
    fn ai_players_log_in_near_a_real_player_and_out_when_switched_off() {
        let (mut l, bot) = holtburg_with_a_bot();
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        assert!(name.starts_with(ai_players::MARKER), "{name}");
        let at = ai_players::map_coords(&l.location_of(bot));
        let metres =
            (dereth_primitives::num::math::hypot(at.0 - HOLTBURG.0, at.1 - HOLTBURG.1)) * 240.0;
        assert!(metres < 150.0, "in Holtburg: {at:?}");
        assert!(ai_players::is_ai_player(&l.ts.world, bot.full()));
        assert!(!ai_players::is_ai_player(&l.ts.world, l.g.full()));
        assert_eq!(ai_players::real_online_count(&l.ts.world), 1);
        assert!(player_manager::get_online_count(&l.ts.world) >= 2);
        assert!(
            player_manager::get_online_player_by_name(&l.ts.world, &name).is_some(),
            "found by its marked name"
        );

        // The cap raised: Holtburg and the land round it filled at once, within it.
        l.ts.world.ai_players.max_total_override = Some(60);
        l.advance(3.0);
        let holtburg = ai_players::towns::TOWNS
            .iter()
            .position(|t| t.name == "Holtburg")
            .expect("Holtburg");
        let full = ai_players::towns::TOWNS[holtburg].size.capacity();
        let logged_in =
            l.ts.world
                .ai_players
                .bots
                .values()
                .filter(|b| !b.advocate)
                .count();
        assert!(logged_in >= full, "{logged_in} at once");
        assert!(
            logged_in <= ai_players::cap(&l.ts.world),
            "{logged_in} within the cap"
        );

        ai_players::set_enabled(&mut l.ts.world, false);
        assert!(
            l.ts.run_until(30.0, |ts| ts.world.ai_players.bots.is_empty()),
            "every AI Player logs out: {:?}",
            ai_players::describe(&l.ts.world)
        );
        assert_eq!(player_manager::get_online_count(&l.ts.world), 1);
    }

    /// A minute after the last real player leaves the world, every AI Player but the Advocates
    /// logs out, though the client is still at character select and the world at full rate.
    #[test]
    fn ordinary_ai_players_leave_a_minute_after_the_last_real_player_and_advocates_stay() {
        let (mut l, _bot) = holtburg_with_a_bot();
        let advocates = advocates_now(&l.ts.world).len();
        let me = l.g;
        l.ts.send_message(
            l.id,
            dereth_primitives::NetQueue::Logon,
            &dereth_protocol::login::LoginExecuteLogOffRequest {
                character: dereth_primitives::ObjectId(me.full()),
            },
        );
        assert!(
            l.ts.run_until(10.0, |ts| player_manager::get_online_player(
                &ts.world,
                me.full()
            )
            .is_none()),
            "offline"
        );
        let ordinary = |l: &Loop| {
            l.ts.world
                .ai_players
                .bots
                .values()
                .filter(|b| !b.advocate)
                .count()
        };
        l.advance(50.0);
        assert!(ordinary(&l) > 0, "they stay under a minute");
        assert!(
            l.ts.run_until(40.0, |ts| ts
                .world
                .ai_players
                .bots
                .values()
                .all(|b| b.advocate)),
            "every AI Player but the Advocates logs out: {:?}",
            ai_players::describe(&l.ts.world)
        );
        assert_eq!(
            advocates_now(&l.ts.world).len(),
            advocates,
            "the Advocates stay"
        );
        assert_eq!(
            l.ts.world.world_manager.game_world_rate, 60,
            "a client is still on"
        );
    }

    #[test]
    fn ai_players_know_their_spells_keep_their_mana_and_never_change() {
        let (mut l, _) = holtburg_with_a_bot();
        l.advance(15.0);
        for bot in in_the_world(&l) {
            let w = &mut l.ts.world;
            // Spells: the trained schools, up to the level each casts reliably.
            let mut castable = 0;
            for school in [
                MagicSchool::CreatureEnchantment,
                MagicSchool::ItemEnchantment,
                MagicSchool::LifeMagic,
                MagicSchool::WarMagic,
                MagicSchool::VoidMagic,
            ] {
                let skill = w
                    .objects
                    .get_mut(bot)
                    .and_then(|o| o.get_creature_skill_school(school))
                    .expect("a skill");
                let o = w.objects.get(bot).expect("in the world");
                if matches!(
                    skill.advancement_class(o),
                    SkillAdvancementClass::Trained | SkillAdvancementClass::Specialized
                ) {
                    castable += ai_players::reliable_level(skill.current(w, bot));
                }
            }
            let known = w
                .objects
                .get(bot)
                .and_then(|o| o.biota.properties_spell_book.as_ref())
                .map_or(0, |b| b.len());
            assert_eq!(castable > 0, known > 0, "{castable} levels, {known} spells");
            println!("AI Player {bot:?}: {castable} spell levels, {known} spells");

            // Mana: full, or again at the director's next look after a cast.
            let full = |ts: &mut TestServer| {
                let w = &mut ts.world;
                let mana = w.objects.get(bot).expect("in the world").mana();
                let max = mana.max_value(&mut StatCtx::in_world(w, bot));
                mana.current(w.objects.get(bot).expect("in the world")) == max
            };
            assert!(l.ts.run_until(3.0, full), "full mana");
            let w = &mut l.ts.world;
            let o = w.objects.get(bot).expect("in the world");

            // No experience, and no vitae.
            let xp = o.total_experience();
            grant_xp(w, bot, 1_000_000, XpType::Kill, ShareType::All);
            let o = w.objects.get(bot).expect("in the world");
            assert_eq!(o.total_experience(), xp, "no experience");
            player_death::inflict_vitae_penalty(w, bot, 5);
            let o = w.objects.get(bot).expect("in the world");
            assert!(o.death_level().is_none(), "no vitae");
        }
    }

    /// A skill an AI Player uses earns it nothing, so its server logs no raise beyond the
    /// experience it has (`HandleActionRaiseSkill ... amount > AvailableExperience`).
    #[test]
    fn ai_players_raise_no_skill_by_use() {
        use empyrean_entity::enums::Skill;
        use empyrean_world::entity::actions::action_queue::run_actions;
        use empyrean_world::entity::actions::i_actor::Actor;
        use empyrean_world::entity::proficiency;
        use empyrean_world::world_objects::player_skills;
        let (mut l, bot) = holtburg_with_a_bot();
        let w = &mut l.ts.world;
        // A trained skill with ranks to go, used harder than ever and long after its last use.
        let skills: Vec<_> = Skill::ALL
            .iter()
            .filter(|s| **s != Skill::None)
            .map(|s| proficiency::get_creature_skill(w, bot, *s))
            .collect();
        let skill = skills
            .into_iter()
            .find(|s| {
                let o = w.objects.get(bot).expect("in the world");
                s.advancement_class(o) >= SkillAdvancementClass::Trained
                    && s.experience_left(w, o) > 1000
            })
            .expect("a trained skill");
        let o = w.objects.get_mut(bot).expect("in the world");
        o.set_available_experience(Some(0));
        o.biota.get_or_add_skill(skill.skill).0.last_used_time = 0.0;
        let spent = |w: &empyrean_world::World| {
            skill.experience_spent(w.objects.get(bot).expect("in the world"))
        };
        let before = spent(w);

        let ((), logged) = crate::support::log_capture::info_lines(|| {
            let w = &mut l.ts.world;
            proficiency::on_success_use(w, bot, skill, 500);
            player_skills::award_skill_xp(w, bot, skill.skill, 500, false);
            run_actions(w, Actor::Object(bot));
            l.advance(1.0);
        });
        let w = &l.ts.world;
        assert!(
            !logged.iter().any(|l| l.contains("HandleActionRaiseSkill")),
            "{logged:?}"
        );
        assert_eq!(spent(w), before, "the skill is unchanged");
        let o = w.objects.get(bot).expect("in the world");
        assert_eq!(o.available_experience(), Some(0), "no experience");
    }

    #[test]
    fn ai_players_turn_away_gifts_and_friends() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        let bare = name.trim_start_matches(ai_players::MARKER).to_owned();

        let mark = l.mark();
        player_inventory::handle_action_give_object_request(&mut l.ts.world, me, bot.full(), 1, 1);
        l.advance(0.5);
        assert!(told(&l, mark, "can't take items"));

        let mark = l.mark();
        player_character::handle_action_add_friend(&mut l.ts.world, me, &bare);
        l.advance(0.5);
        assert!(told(&l, mark, "can't be added as a friend"));

        let mark = l.mark();
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: "hello".into(),
            target_name: bare,
        });
        l.advance(0.5);
        assert!(told(&l, mark, "is an AI Player and can't reply"));
    }

    #[test]
    fn ai_players_walk_about_town_as_a_client_moves_and_the_player_sees_them() {
        let (mut l, _) = holtburg_with_a_bot();
        let mark = l.mark();
        let bots = in_the_world(&l);
        let start: Vec<Position> = bots.iter().map(|b| l.location_of(*b)).collect();
        let mut farthest = vec![0.0f64; bots.len()];
        for _ in 0..60 {
            ai_players::planner::Planner::wait(&mut l.ts.world, Duration::from_secs(60));
            l.advance(1.0);
            for (i, b) in bots.iter().enumerate() {
                let Some(at) = l.ts.world.objects.get(*b).and_then(WorldObject::location) else {
                    continue;
                };
                let (a, s) = (
                    ai_players::map_coords(&at),
                    ai_players::map_coords(&start[i]),
                );
                farthest[i] = farthest[i]
                    .max(dereth_primitives::num::math::hypot(a.0 - s.0, a.1 - s.1) * 240.0);
                let from_centre =
                    dereth_primitives::num::math::hypot(a.0 - HOLTBURG.0, a.1 - HOLTBURG.1) * 240.0;
                assert!(from_centre < 200.0, "stays in town: {from_centre} m");
                let shopping =
                    l.ts.world
                        .ai_players
                        .bots
                        .get(&b.full())
                        .and_then(|x| x.day.as_ref())
                        .is_some_and(|d| {
                            use ai_players::schedule::Phase;
                            matches!(
                                d.phase,
                                Phase::AtDoor { .. }
                                    | Phase::Entering { .. }
                                    | Phase::Shopping { .. }
                                    | Phase::Leaving { .. }
                            )
                        });
                assert!(!at.indoors() || shopping, "indoors only in a shop: {at:?}");
            }
        }
        println!("AI Players walked: {farthest:?} m");
        assert!(
            farthest.iter().any(|d| *d > 5.0),
            "someone walked: {farthest:?}"
        );
        // Errands at the town's places, and no two standing on one spot.
        let places = ai_players::places::of_town(&mut l.ts.world, 11);
        assert!(
            places
                .iter()
                .any(|p| p.kind == ai_players::places::Kind::Shop),
            "Holtburg has shops"
        );
        let w = &l.ts.world;
        let errands: Vec<_> = w
            .ai_players
            .bots
            .values()
            .filter_map(|b| b.errand)
            .collect();
        println!(
            "{} places in Holtburg; errands now: {errands:?}",
            places.len()
        );
        let spots: Vec<[f32; 2]> = w
            .ai_players
            .bots
            .values()
            .filter(|b| b.walk.is_none() && !b.sitting && b.hunt.is_none())
            .filter_map(|b| w.sessions.player(b.session))
            .filter_map(|p| w.objects.get(p).and_then(WorldObject::location))
            .map(|l| {
                let g = ai_players::walk::global(&l);
                [g[0], g[1]]
            })
            .collect();
        for (i, a) in spots.iter().enumerate() {
            for b in &spots[i + 1..] {
                let d = dereth_primitives::num::math::hypotf(a[0] - b[0], a[1] - b[1]);
                assert!(d > 1.0, "two AI Players on one spot: {d} m apart");
            }
        }
        let seen: Vec<MovementPositionEvent> = l.since(mark);
        assert!(
            seen.iter().any(|m| bots.iter().any(|b| m.id.0 == b.full())),
            "the player saw an AI Player move"
        );
    }

    #[test]
    fn town_levels_come_from_the_land_round_each_town() {
        let mut l = create_character(&[44, 6, 21, 22, 24]);
        let w = &mut l.ts.world;
        let mut by_name = std::collections::BTreeMap::new();
        for (i, t) in ai_players::towns::TOWNS.iter().enumerate() {
            let level = ai_players::levels::town_level(w, i);
            println!("{:>22}: {level:>3} (first guess {})", t.name, t.level);
            by_name.insert(t.name, level);
        }
        assert!(
            by_name["Holtburg"] <= 15,
            "a starting town is for new characters"
        );
        assert!(by_name["Yaraq"] <= 15 && by_name["Shoushi"] <= 15);
        for far in ["Fort Tethana", "Wai Jhou", "Ayan Baqur", "Kara"] {
            assert!(by_name[far] >= 60, "{far} is for seasoned characters");
        }
        let holtburg = ai_players::levels::block_at(42.28, 33.31);
        assert!(
            !ai_players::levels::around(w, holtburg, 1).is_empty(),
            "creatures round Holtburg"
        );
    }

    /// A load run: AI Players logged in across every town in steps (`AI_PLAYERS_LOAD`, default
    /// 50,100,200,300), each step played for `AI_PLAYERS_SECONDS` (default 120) at real speed,
    /// and what the world spent on it. Run it in release:
    /// `cargo test --release -p empyrean-testkit --features real-content --test all ai_players_load -- --ignored --nocapture`.
    #[test]
    #[ignore = "a load run, by hand"]
    fn ai_players_load() {
        let steps: Vec<usize> = std::env::var("AI_PLAYERS_LOAD")
            .unwrap_or_else(|_| "50,100,200,300".into())
            .split(',')
            .filter_map(|n| n.trim().parse().ok())
            .collect();
        let seconds: usize = std::env::var("AI_PLAYERS_SECONDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(120);
        let mut l = create_character(&[44, 6, 21, 22, 24]);
        l.enter_world();
        let towns: Vec<usize> = ai_players::towns::of(&l.ts.world)
            .into_iter()
            .map(|(i, _)| i)
            .collect();
        {
            let w = &mut l.ts.world;
            w.ai_players.pinned = true;
            w.ai_players.max_total_override = Some(10_000);
            ai_players::set_enabled(w, true);
        }
        let rss = || {
            std::process::Command::new("ps")
                .args(["-o", "rss=", "-p", &std::process::id().to_string()])
                .output()
                .ok()
                .and_then(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .trim()
                        .parse::<u64>()
                        .ok()
                })
                .map_or(0, |kb| kb / 1024)
        };
        println!(
            "AI Players load run: {} towns, {seconds} s a step",
            towns.len()
        );
        println!(
            "{:>5} {:>9} {:>9} {:>9} {:>9} {:>10} {:>9} {:>8}",
            "bots",
            "build ms",
            "tick avg",
            "tick p95",
            "tick max",
            "landblocks",
            "objects",
            "RSS MB"
        );
        let mut made = 0;
        for &n in &steps {
            // Log in up to n, one town after another.
            let started = std::time::Instant::now();
            let before = made;
            while made < n {
                let town = towns[made % towns.len()];
                ai_players::log_in_at(&mut l.ts.world, town).expect("a login");
                made += 1;
                for _ in 0..3 {
                    l.ts.step();
                }
            }
            #[allow(clippy::cast_precision_loss)]
            let build = started.elapsed().as_secs_f64() * 1000.0 / (made - before).max(1) as f64;
            // Settle: every login done and placed.
            l.advance(10.0);

            // Play at real speed and time each tick.
            let mut ticks = Vec::new();
            for _ in 0..seconds {
                let second = std::time::Instant::now();
                for _ in 0..60 {
                    let t = std::time::Instant::now();
                    l.ts.step();
                    ticks.push(t.elapsed().as_secs_f64() * 1000.0);
                }
                if let Some(rest) = Duration::from_secs(1).checked_sub(second.elapsed()) {
                    std::thread::sleep(rest);
                }
            }
            ticks.sort_by(f64::total_cmp);
            #[allow(clippy::cast_precision_loss)]
            let avg = ticks.iter().sum::<f64>() / ticks.len() as f64;
            let p95 = ticks[ticks.len() * 95 / 100];
            let max = ticks.last().copied().unwrap_or(0.0);
            let w = &l.ts.world;
            let in_world = w
                .ai_players
                .bots
                .values()
                .filter(|b| b.stage == Stage::InWorld)
                .count();
            println!(
                "{:>5} {:>9.1} {:>9.2} {:>9.2} {:>9.2} {:>10} {:>9} {:>8}",
                in_world,
                build,
                avg,
                p95,
                max,
                empyrean_world::managers::landblock_manager::get_loaded_landblocks(w).len(),
                w.objects.len(),
                rss()
            );
        }
    }

    #[test]
    fn a_hunter_walks_out_from_town_and_fights_monsters_of_its_level() {
        let (mut l, _) = holtburg_with_a_bot();
        let w = &mut l.ts.world;
        ai_players::set_enabled(w, false);
        w.ai_players.pinned = true;
        let me = ai_players::map_coords(&l.location());
        let w = &mut l.ts.world;
        let ground = ai_players::hunt::pick_ground(w, me, 1500.0, &[me], 400.0).expect("a ground");
        let level = ai_players::hunt::level_for(w, ground).expect("a level");
        // Only this hunter: no more logins round the real player.
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have + 1);
        ai_players::set_enabled(w, true);
        ai_players::log_in_hunter_at(w, ground).expect("a hunter");
        let mut hunter = None;
        let mut fought = false;
        let mut looted = false;
        let mut arrived = false;
        for second in 0..400 {
            ai_players::planner::Planner::wait(&mut l.ts.world, Duration::from_secs(60));
            l.advance(1.0);
            let w = &l.ts.world;
            if second % 15 == 0 {
                println!("{second} s: {:?}", ai_players::describe(w));
            }
            let Some((id, b)) = w.ai_players.bots.iter().find(|(_, b)| b.hunt.is_some()) else {
                continue;
            };
            hunter = Some(*id);
            let h = b.hunt.as_ref().expect("a hunter");
            arrived |= h.arrived;
            fought |= h.kills > 0;
            looted |= h.looted > 0;
            if fought && looted {
                break;
            }
        }
        let id = hunter.expect("the hunter logged in");
        let made =
            l.ts.world
                .objects
                .get(ObjectGuid::new(id))
                .and_then(WorldObject::level);
        println!(
            "Hunter level {made:?} for ground {ground:04X} (level {level}): arrived {arrived}, fought {fought}: {:?}",
            ai_players::describe(&l.ts.world)
        );
        assert!(arrived, "the hunter reached its ground");
        assert!(fought, "the hunter killed a monster");
        assert!(looted, "the hunter looted a corpse");
    }

    /// `PROGRESS`/`RESULT` lines for a load run: the world's tick times over `ticks`, its
    /// landblocks, objects and memory, the AI Players by kind, and the route planner's backlog.
    fn load_line(kind: &str, l: &Loop, ticks: &mut [f64], extra: &str) -> String {
        ticks.sort_by(f64::total_cmp);
        #[allow(clippy::cast_precision_loss)]
        let avg = ticks.iter().sum::<f64>() / ticks.len().max(1) as f64;
        let p95 = ticks.get(ticks.len() * 95 / 100).copied().unwrap_or(0.0);
        let max = ticks.last().copied().unwrap_or(0.0);
        let w = &l.ts.world;
        let bots = &w.ai_players.bots;
        let in_world = bots.values().filter(|b| b.stage == Stage::InWorld).count();
        let hunters = bots.values().filter(|b| b.hunt.is_some()).count();
        let out = bots
            .values()
            .filter(|b| b.hunt.as_ref().is_some_and(|h| h.arrived))
            .count();
        let fighting = bots
            .values()
            .filter(|b| b.hunt.as_ref().is_some_and(|h| h.target.is_some()))
            .count();
        let (backlog, answered, busy) = ai_players::planner::Planner::stats(w);
        let rss = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .ok()
            .and_then(|o| {
                String::from_utf8_lossy(&o.stdout)
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
            .map_or(0, |kb| kb / 1024);
        format!(
            "{kind} bots {in_world}/{} hunters {hunters} (at ground {out}, fighting {fighting}) \
             tick avg {avg:.2} p95 {p95:.2} max {max:.1} ms, landblocks {}, objects {}, RSS {rss} MB, \
             routes {answered} (planner {busy:.0} s, backlog {backlog}), failures {:?}{extra}",
            bots.len(),
            empyrean_world::managers::landblock_manager::get_loaded_landblocks(w).len(),
            w.objects.len(),
            w.ai_players.failures,
        )
    }

    /// Runs the world one second at real speed, timing each tick.
    fn real_second(l: &mut Loop, ticks: &mut Vec<f64>) {
        let second = std::time::Instant::now();
        for _ in 0..60 {
            let t = std::time::Instant::now();
            l.ts.step();
            ticks.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        if let Some(rest) = Duration::from_secs(1).checked_sub(second.elapsed()) {
            std::thread::sleep(rest);
        }
    }

    /// A load run with hunters: 299 stand-in players spread as far apart as the land with
    /// monsters allows, and the director filling towns and hunting grounds round them up to each
    /// cap in `AI_PLAYERS_CAPS` (default 100,200,300,500), each then played for
    /// `AI_PLAYERS_SECONDS` (default 120) at real speed. Prints a `PROGRESS` line every 10 s and
    /// a `RESULT` line per cap. In release:
    /// `cargo test --release -p empyrean-testkit --features real-content --test all ai_players_hunter_load -- --ignored --nocapture`.
    #[test]
    #[ignore = "a load run, by hand"]
    fn ai_players_hunter_load() {
        let caps: Vec<u32> = std::env::var("AI_PLAYERS_CAPS")
            .unwrap_or_else(|_| "100,200,300,500".into())
            .split(',')
            .filter_map(|n| n.trim().parse().ok())
            .collect();
        let seconds: usize = std::env::var("AI_PLAYERS_SECONDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(120);
        let players: usize = std::env::var("AI_PLAYERS_PLAYERS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(299);
        let mut l = create_character(&[44, 6, 21, 22, 24]);
        l.enter_world();

        // The stand-ins: farthest-point picks over every landblock with monsters outdoors.
        let started = std::time::Instant::now();
        let w = &mut l.ts.world;
        let land: Vec<u16> = (0..=0xFFFFu16)
            .filter(|&b| !ai_players::levels::of_block(w, b).is_empty())
            .collect();
        let at = |b: u16| ai_players::hunt::map_centre(b);
        let mut picked = vec![ai_players::levels::block_at(42.28, 33.31)];
        let mut nearest: Vec<f64> = land
            .iter()
            .map(|&b| ai_players::levels::distance_between(at(b), at(picked[0])))
            .collect();
        while picked.len() < players {
            let (i, _) = nearest
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .expect("land");
            let b = land[i];
            picked.push(b);
            for (j, &o) in land.iter().enumerate() {
                nearest[j] = nearest[j].min(ai_players::levels::distance_between(at(o), at(b)));
            }
        }
        let spacing = nearest.iter().copied().fold(0.0f64, f64::max);
        println!(
            "PROGRESS {} landblocks with monsters; {} stand-ins, none farther than {spacing:.0} m from one, in {:.1} s",
            land.len(),
            picked.len(),
            started.elapsed().as_secs_f64()
        );
        w.ai_players.extra_anchors = picked.iter().map(|&b| at(b)).collect();
        w.ai_players.fast_fill = true;
        ai_players::set_enabled(w, true);

        for &cap in &caps {
            l.ts.world.ai_players.max_total_override = Some(cap);
            // Fill to the cap at real speed, reporting every 10 s.
            let fill = std::time::Instant::now();
            let mut ticks = Vec::new();
            let mut last = std::time::Instant::now();
            // The most there have been, and since when: demand met is no more logins for 20 s.
            let mut most = (0, std::time::Instant::now());
            loop {
                real_second(&mut l, &mut ticks);
                let w = &l.ts.world;
                let active = w
                    .ai_players
                    .bots
                    .values()
                    .filter(|b| b.stage == Stage::InWorld)
                    .count();
                let total = w.ai_players.bots.len();
                if total > most.0 {
                    most = (total, std::time::Instant::now());
                }
                let met = most.1.elapsed() >= Duration::from_secs(20);
                let full = active >= usize::try_from(cap).unwrap_or(usize::MAX) || met;
                if last.elapsed() >= Duration::from_secs(10) || full {
                    last = std::time::Instant::now();
                    println!(
                        "{}",
                        load_line(
                            &format!(
                                "PROGRESS cap {cap} filling {:.0} s:",
                                fill.elapsed().as_secs_f64()
                            ),
                            &l,
                            &mut ticks,
                            ""
                        )
                    );
                    ticks.clear();
                }
                if full || fill.elapsed() > Duration::from_secs(900) {
                    break;
                }
            }
            // Play at the cap.
            let mut ticks = Vec::new();
            let mut window = Vec::new();
            let mut last = std::time::Instant::now();
            for _ in 0..seconds {
                let mut one = Vec::new();
                real_second(&mut l, &mut one);
                window.extend_from_slice(&one);
                ticks.extend(one);
                if last.elapsed() >= Duration::from_secs(10) {
                    last = std::time::Instant::now();
                    println!(
                        "{}",
                        load_line(&format!("PROGRESS cap {cap} playing:"), &l, &mut window, "")
                    );
                    window.clear();
                }
            }
            println!(
                "{}",
                load_line(
                    &format!("RESULT cap {cap}:"),
                    &l,
                    &mut ticks,
                    &format!(
                        ", filled in {:.0} s",
                        fill.elapsed().as_secs_f64() - seconds as f64
                    )
                )
            );
        }
    }

    #[test]
    fn a_town_ai_player_buffs_a_real_player_who_lacks_its_buffs() {
        let (mut l, _) = holtburg_with_a_bot();
        let me = l.g;
        // The real player waits beside Holtburg's lifestone, where players stand.
        let stone = ai_players::places::of_town(&mut l.ts.world, 11)
            .iter()
            .find(|p| p.kind == ai_players::places::Kind::Lifestone)
            .map(|p| p.at)
            .expect("Holtburg's lifestone");
        let beside = ai_players::walk::ground_at(&l.ts.world, stone[0] + 4.0, stone[1], 0.0);
        player_location::teleport(&mut l.ts.world, me, &beside, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(1.0);
        let holtburg = ai_players::towns::TOWNS
            .iter()
            .position(|t| t.name == "Holtburg")
            .expect("Holtburg");
        // Town AI Players until one has buffs to give.
        l.ts.world.ai_players.max_total_override = Some(40);
        let mut buffer = None;
        for _ in 0..30 {
            buffer = l.ts.world.ai_players.bots.iter().find_map(|(id, b)| {
                let p = ObjectGuid::new(*id);
                (b.hunt.is_none()
                    && b.stage == Stage::InWorld
                    && creature_equipment::get_equipped_wand(&l.ts.world, p).is_some()
                    && !ai_players::buff::buffs_of(&l.ts.world, p).is_empty())
                .then_some(p)
            });
            if buffer.is_some() {
                break;
            }
            ai_players::log_in_at(&mut l.ts.world, holtburg).expect("a login");
            l.advance(3.0);
        }
        let buffer = buffer.expect("a town AI Player with buffs");
        let buffs = ai_players::buff::buffs_of(&l.ts.world, buffer);
        let lacked = buffs
            .iter()
            .filter(|s| {
                ai_players::buff::wanted(&l.ts.world, me, **s)
                    && ai_players::buff::lacks(&l.ts.world, me, **s)
            })
            .count();
        assert!(lacked > 0, "the real player lacks its buffs");

        let mine = |l: &Loop| {
            l.ts.world
                .objects
                .get(me)
                .and_then(|o| o.biota.properties_enchantment_registry.as_ref())
                .map_or(0, |r| {
                    r.iter()
                        .filter(|e| ai_players::is_ai_player(&l.ts.world, e.caster_object_id))
                        .count()
                })
        };
        let mut got = 0;
        for _ in 0..120 {
            ai_players::planner::Planner::wait(&mut l.ts.world, Duration::from_secs(60));
            l.advance(1.0);
            got = mine(&l);
            if got >= lacked.min(3) {
                break;
            }
        }
        println!(
            "{} buffs known, {lacked} lacked, {got} given: {:?}",
            buffs.len(),
            ai_players::describe(&l.ts.world)
        );
        assert!(got > 0, "the real player was buffed by an AI Player");
        let rounds: Vec<usize> =
            l.ts.world
                .ai_players
                .bots
                .values()
                .filter_map(|b| b.buffing.as_ref().map(|x| x.cast as usize + x.left.len()))
                .collect();
        assert!(
            rounds.iter().all(|n| *n <= 5),
            "five buffs a round at most: {rounds:?}"
        );
        assert!(l.ts.world.ai_players.buffs_cast > 0);
    }

    /// A real player recruits an AI Player into a fellowship: it follows them across town and
    /// into a dungeon, fights what attacks them, leaves its kill for them to loot, and logs out
    /// when the fellowship is gone.
    #[test]
    fn an_ai_player_in_a_fellowship_follows_and_fights_beside_its_player() {
        let (mut l, bot, academy) = holtburg_with_a_bot_from_the_academy();
        let me = l.g;
        let w = &mut l.ts.world;
        // No more logins: this AI Player only.
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        l.advance(0.5);
        let w = &l.ts.world;
        assert!(
            w.ai_players
                .bots
                .get(&bot.full())
                .is_some_and(|b| b.fellow.is_some()),
            "the AI Player joined: {:?}",
            ai_players::describe(w)
        );
        assert_eq!(
            player_fellowship::fellowship(w, bot),
            player_fellowship::fellowship(w, me)
        );

        // Across town: from beside the lifestone 25 m directly away from the Town Network
        // portal, a client's steps.
        let stone = ai_players::places::of_town(&mut l.ts.world, 11)
            .iter()
            .find(|p| p.kind == ai_players::places::Kind::Lifestone)
            .map(|p| p.at)
            .expect("Holtburg's lifestone");
        let portal = [
            f32::from(0xA9u8) * 192.0 + 16.4,
            f32::from(0xB4u8) * 192.0 + 55.6,
        ];
        let (dx, dy) = (stone[0] - portal[0], stone[1] - portal[1]);
        let len = dereth_primitives::num::math::hypotf(dx, dy);
        let (ux, uy) = (dx / len, dy / len);
        let heading = dereth_primitives::num::math::atan2f(ux, uy);
        let start = [stone[0] + ux * 4.0, stone[1] + uy * 4.0];
        let here = ai_players::walk::ground_at(&l.ts.world, start[0], start[1], heading);
        player_location::teleport(&mut l.ts.world, me, &here, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(4.0);
        for i in 1..=50u8 {
            let k = f32::from(i) * 0.5;
            let at = ai_players::walk::ground_at(
                &l.ts.world,
                start[0] + ux * k,
                start[1] + uy * k,
                heading,
            );
            l.action(&autonomous(&at));
            l.advance(0.1);
        }
        let mut gap = f32::MAX;
        for _ in 0..30 {
            l.advance(0.5);
            let (a, b) = (
                ai_players::walk::global(&l.location()),
                ai_players::walk::global(&l.location_of(bot)),
            );
            gap = dereth_primitives::num::math::hypotf(a[0] - b[0], a[1] - b[1]);
            if gap < 7.0 {
                break;
            }
        }
        assert!(!l.location().indoors(), "still in Holtburg");
        assert!(
            gap < 7.0,
            "the AI Player followed across town: {gap} m behind"
        );

        // A drudge attacks the player: the AI Player kills it.
        l.admin_command("@create drudgeskulker");
        let drudge = l.nearby_wcid(DRUDGE_SKULKER)[0];
        let mut dead = false;
        for _ in 0..120 {
            l.advance(0.5);
            if l.ts
                .world
                .objects
                .get(drudge)
                .is_none_or(|o| o.health().current(o) == 0)
            {
                dead = true;
                break;
            }
        }
        let fight =
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .and_then(|b| b.fellow.as_ref().map(|f| (f.fight.attacks, f.fight.kills)));
        assert!(dead, "the drudge died: {fight:?}");
        assert!(
            fight.is_some_and(|(a, _)| a > 0),
            "the AI Player fought: {fight:?}"
        );
        l.advance(2.0);
        let c = *l
            .nearby(|o| o.killer_id() == Some(bot.full()))
            .first()
            .expect("the drudge's corpse, killed by the AI Player");
        assert!(
            corpse::has_permission(&mut l.ts.world, c, me),
            "its kill is the player's to loot"
        );

        // Into a dungeon: through the portal after the player, using it.
        let _ = academy;
        let portal = beside_the_town_network_portal(&mut l, Some(bot));
        use_the_portal(&mut l, portal);
        let mut followed = false;
        for _ in 0..40 {
            l.advance(0.5);
            let (a, b) = (l.location(), l.location_of(bot));
            if a.landblock() == b.landblock() && b.indoors() {
                followed = true;
                break;
            }
        }
        assert!(
            followed,
            "the AI Player followed into the dungeon: {:?}",
            ai_players::describe(&l.ts.world)
        );
        // It remembers the kill and the way in.
        let asked = scripted(&mut l.ts.world);
        l.advance(4.0);
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: "where are we?".into(),
            target_name: name.trim_start_matches(ai_players::MARKER).to_owned(),
        });
        answered(&mut l);
        let q = context_of(&asked, "where are we");
        println!("{q}");
        let events = q
            .lines()
            .find(|x| x.starts_with("events: "))
            .unwrap_or_default();
        assert!(
            events.contains("through a portal in a dungeon") && events.contains("Drudge Skulker"),
            "{q}"
        );

        // The fellowship disbanded: it logs out.
        player_fellowship::fellowship_quit(&mut l.ts.world, me, true);
        let gone = l.ts.run_until(20.0, |ts| {
            ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .is_none_or(|b| b.stage == Stage::LoggingOut)
        });
        assert!(gone, "the AI Player logged out");
    }

    /// The questions a stand-in was asked, oldest first.
    type Asked = std::sync::Arc<std::sync::Mutex<Vec<ai_players::chat::Turn>>>;

    /// Claude's stand-in: answers by the words in the player's line, with the commands they ask
    /// for, and keeps each question.
    #[derive(Debug, Default)]
    struct Scripted {
        asked: Asked,
    }

    /// Tokens the stand-in says each answer took.
    const USAGE: ai_players::chat::Usage = ai_players::chat::Usage {
        input: 50,
        cache_read: 2000,
        cache_write: 100,
        output: 30,
    };

    impl ai_players::chat::Backend for Scripted {
        fn answer(
            &self,
            turn: &ai_players::chat::Turn,
        ) -> Result<ai_players::chat::Reply, ai_players::chat::Failure> {
            use ai_players::chat::Part;
            assert!(turn.system.contains("Dereth"), "the lore prompt");
            assert!(turn.system.contains("`attack`"), "the commands' guide");
            assert!(turn.system.contains("`foes`"), "the legend");
            let n = turn.parts.len();
            let q = turn
                .parts
                .iter()
                .rposition(|p| matches!(p, Part::Said(_)))
                .expect("a question");
            assert!(
                (n - q).is_multiple_of(2),
                "the question, its context, then any look-ups"
            );
            let (Part::Said(said), Part::Context(context)) = (&turn.parts[q], &turn.parts[q + 1])
            else {
                panic!("the words, then the context: {:?}", &turn.parts[q..]);
            };
            assert!(context.starts_with("now: T+"), "{context}");
            let Part::Context(last) = &turn.parts[n - 1] else {
                panic!("ends with context: {:?}", turn.parts[n - 1]);
            };
            if let Ok(mut a) = self.asked.lock() {
                a.push(turn.clone());
            }
            // `lookup:` and words: a look-up of them, then an answer from what it found;
            // `lookups:`, a look-up every time.
            let looked_up = last.starts_with("wiki (looked up ");
            if let Some(at) = said.find("lookup:").or_else(|| said.find("lookups:")) {
                let query = said[at..].split_once(':').map_or("", |(_, q)| q.trim());
                let text = if looked_up && !said.contains("lookups:") {
                    let found: String = last.chars().take(120).collect();
                    serde_json::json!({"say": format!("From my notes: {found}"), "commands": []})
                } else {
                    serde_json::json!({"say": "", "commands": [
                        {"command": "look_up", "target": "", "detail": query, "seconds": 0}
                    ]})
                }
                .to_string();
                return Ok(ai_players::chat::Reply {
                    content: serde_json::json!([{"type": "text", "text": &text}]),
                    text,
                    usage: USAGE,
                });
            }
            // `reply:` and a key: the long answer filed under it.
            if let Some(at) = said.find("reply:") {
                let key = said[at + 6..].trim().to_owned();
                let text = REPLIES
                    .lock()
                    .ok()
                    .and_then(|r| r.get(&key).cloned())
                    .unwrap_or_default();
                return Ok(ai_players::chat::Reply {
                    content: serde_json::json!([{"type": "text", "text": &text}]),
                    text,
                    usage: USAGE,
                });
            }
            // `json:` and an answer: that answer, as Claude might give it.
            if let Some(at) = said.find("json:") {
                let text = said[at + 5..].to_owned();
                return Ok(ai_players::chat::Reply {
                    content: serde_json::json!([{"type": "text", "text": &text}]),
                    text,
                    usage: USAGE,
                });
            }
            // A remark's cue: a line of its own.
            if said.starts_with(REMARK_CUE) {
                let text =
                    serde_json::json!({"say": "Did you see that one?", "commands": []}).to_string();
                return Ok(ai_players::chat::Reply {
                    content: serde_json::json!([{"type": "text", "text": &text}]),
                    text,
                    usage: USAGE,
                });
            }
            let said = said.to_lowercase();
            let cmd = |name: &str, target: &str, detail: &str, seconds: i64| serde_json::json!({"command": name, "target": target, "detail": detail, "seconds": seconds});
            let (say, commands) = if said.contains("follow") {
                (
                    "Lead on, I'm right behind you.",
                    vec![cmd("follow", "me", "", 0)],
                )
            } else if said.contains("hang out") {
                ("Sure, I'll wait here.", vec![cmd("stay", "", "", 60)])
            } else if said.contains("carry on") {
                ("Back to it, then.", vec![cmd("carry_on", "", "", 0)])
            } else if said.contains("attack") {
                ("On it!", vec![cmd("attack", "nearest", "", 0)])
            } else if said.contains("passive") {
                ("I'll hold back.", vec![cmd("stance", "", "passive", 0)])
            } else if said.contains("come here") {
                ("Coming.", vec![cmd("come_here", "me", "", 0)])
            } else if said.contains("wave") {
                ("Hi!", vec![cmd("emote", "", "wave", 0)])
            } else {
                ("Well met, traveller.", Vec::new())
            };
            let text = serde_json::json!({"say": say, "commands": commands}).to_string();
            Ok(ai_players::chat::Reply {
                content: serde_json::json!([{"type": "text", "text": &text}]),
                text,
                usage: USAGE,
            })
        }
    }

    /// Answers too long to say in a line, by key, for `reply:<key>`.
    static REPLIES: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<String, String>>,
    > = std::sync::LazyLock::new(Default::default);

    /// Tells AI Player `to` something the stand-in answers with `answer`, however long.
    fn long_answer(l: &mut Loop, to: ObjectGuid, key: &str, answer: &serde_json::Value) {
        if let Ok(mut r) = REPLIES.lock() {
            r.insert(key.to_owned(), answer.to_string());
        }
        let name = player::player_name(&l.ts.world, to).expect("a name");
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: format!("reply:{key}"),
            target_name: name,
        });
    }

    /// Claude's stand-in answers in this world: what it is asked.
    fn scripted(w: &mut empyrean_world::World) -> Asked {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "ai-reports-{}-{}.jsonl",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&file);
        w.ai_players.reports.file = Some(file);
        let s = Scripted::default();
        let asked = std::sync::Arc::clone(&s.asked);
        w.ai_players.chat_backend = Some(std::sync::Arc::new(s));
        asked
    }

    /// The context sent with the newest question whose words hold `text`.
    fn context_of(asked: &Asked, text: &str) -> String {
        asked
            .lock()
            .ok()
            .and_then(|a| {
                a.iter()
                    .rev()
                    .find_map(|t| match &t.parts[t.parts.len() - 2..] {
                        [ai_players::chat::Part::Said(s), ai_players::chat::Part::Context(c)]
                            if s.contains(text) =>
                        {
                            Some(c.clone())
                        }
                        _ => None,
                    })
            })
            .unwrap_or_default()
    }

    /// Lets the stand-in answer and the answers come back, then waits out the per-player limit.
    fn answered(l: &mut Loop) {
        for _ in 0..3 {
            l.advance(0.5);
            ai_players::chat::Chat::wait(&mut l.ts.world, Duration::from_secs(10));
        }
        l.advance(2.0);
    }

    /// A real player talks to an AI Player: a tell is answered by tell, and said aloud, "follow
    /// me", "hang out here" and "carry on" have it follow, wait and go back to its day.
    #[test]
    fn an_ai_player_answers_and_follows_waits_and_carries_on_when_asked() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        scripted(w);
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        let bare = name.trim_start_matches(ai_players::MARKER).to_owned();
        let first = bare
            .split_whitespace()
            .next()
            .expect("a first name")
            .to_owned();

        // Beside the lifestone, facing away from the Town Network portal.
        let stone = ai_players::places::of_town(&mut l.ts.world, 11)
            .iter()
            .find(|p| p.kind == ai_players::places::Kind::Lifestone)
            .map(|p| p.at)
            .expect("Holtburg's lifestone");
        let portal = [
            f32::from(0xA9u8) * 192.0 + 16.4,
            f32::from(0xB4u8) * 192.0 + 55.6,
        ];
        let (dx, dy) = (stone[0] - portal[0], stone[1] - portal[1]);
        let len = dereth_primitives::num::math::hypotf(dx, dy);
        let (ux, uy) = (dx / len, dy / len);
        let heading = dereth_primitives::num::math::atan2f(ux, uy);
        let start = [stone[0] + ux * 4.0, stone[1] + uy * 4.0];
        let here = ai_players::walk::ground_at(&l.ts.world, start[0], start[1], heading);
        player_location::teleport(&mut l.ts.world, me, &here, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(2.0);
        let walk = |l: &mut Loop, from: f32, to: f32| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let steps = ((to - from) * 2.0) as u32;
            for i in 0..=steps {
                #[allow(clippy::cast_precision_loss)]
                let k = from + i as f32 * 0.5;
                let at = ai_players::walk::ground_at(
                    &l.ts.world,
                    start[0] + ux * k,
                    start[1] + uy * k,
                    heading,
                );
                l.action(&autonomous(&at));
                l.advance(0.1);
            }
        };
        let apart = |l: &Loop| {
            let (a, b) = (
                ai_players::walk::global(&l.location()),
                ai_players::walk::global(&l.location_of(bot)),
            );
            dereth_primitives::num::math::hypotf(a[0] - b[0], a[1] - b[1])
        };

        // A tell from an admin (shown as `+Name`), answered by tell.
        if let Some(c) =
            l.ts.world
                .objects
                .get_mut(me)
                .and_then(|o| o.player.as_mut())
                .and_then(|p| p.player.character.as_mut())
        {
            c.is_plussed = true;
        }
        assert!(player::player_name(&l.ts.world, me).is_some_and(|n| n.starts_with('+')));
        let mark = l.mark();
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: "Hello there".into(),
            target_name: bare.clone(),
        });
        answered(&mut l);
        let tells = l.since::<dereth_protocol::comms::CommunicationHearDirectSpeech>(mark);
        assert!(
            tells
                .iter()
                .any(|t| t.message == "Well met, traveller." && t.sender_id.0 == bot.full()),
            "the AI Player told the player back: {:?}",
            tells.iter().map(|t| &t.message).collect::<Vec<_>>()
        );

        // "Come here" by tell: it comes over and waits.
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: "come here".into(),
            target_name: bare.clone(),
        });
        answered(&mut l);
        let waiting = |l: &Loop| {
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .is_some_and(|b| b.hold_until > 0.0 && b.fellow.is_none())
        };
        for _ in 0..60 {
            l.advance(0.5);
            if waiting(&l) {
                break;
            }
        }
        let close = apart(&l);
        assert!(
            waiting(&l) && close < 6.0,
            "it came over and waits: {close} m off"
        );

        // "Follow me", said aloud by name: it follows across town.
        let mark = l.mark();
        l.action(&dereth_protocol::comms::CommunicationTalk {
            message: format!("{first}, follow me"),
        });
        answered(&mut l);
        let said = l.since::<dereth_protocol::comms::CommunicationHearSpeech>(mark);
        assert!(
            said.iter()
                .any(|t| t.sender_id.0 == bot.full() && t.message.contains("behind you")),
            "the AI Player answered aloud: {:?} {:?}",
            said.iter()
                .map(|t| (&t.sender_name, &t.message))
                .collect::<Vec<_>>(),
            ai_players::describe(&l.ts.world)
        );
        let following = |l: &Loop| {
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .and_then(|b| b.fellow.as_ref())
                .is_some_and(|f| f.follow == me && !f.in_fellowship)
        };
        assert!(
            following(&l),
            "it follows: {:?}",
            ai_players::describe(&l.ts.world)
        );
        walk(&mut l, 0.0, 20.0);
        let mut gap = f32::MAX;
        for _ in 0..30 {
            l.advance(0.5);
            gap = apart(&l);
            if gap < 7.0 {
                break;
            }
        }
        assert!(gap < 7.0, "it followed: {gap} m behind");

        // "Hang out here": it stays as the player walks on.
        l.action(&dereth_protocol::comms::CommunicationTalk {
            message: format!("{first}, hang out here for a minute"),
        });
        answered(&mut l);
        let held = l.location_of(bot);
        walk(&mut l, 20.0, 35.0);
        l.advance(3.0);
        let moved = {
            let (a, b) = (
                ai_players::walk::global(&held),
                ai_players::walk::global(&l.location_of(bot)),
            );
            dereth_primitives::num::math::hypotf(a[0] - b[0], a[1] - b[1])
        };
        assert!(moved < 1.0, "it waited: moved {moved} m");

        // "Follow me" again, then "carry on": it goes back to its day.
        l.action(&dereth_protocol::comms::CommunicationTalk {
            message: format!("{first}, follow me"),
        });
        answered(&mut l);
        assert!(following(&l), "it follows again");
        l.action(&dereth_protocol::comms::CommunicationTalk {
            message: format!("Thanks {first}, carry on"),
        });
        answered(&mut l);
        assert!(!following(&l), "it went back to its day");
        let c = l.ts.world.ai_players.chat.as_ref().expect("talking");
        assert!(c.replies >= 5 && c.failures == 0, "{c:?}");
    }

    /// What a pack holds, by kind: (pyreals, notes' worth, weapons, armor, jewelry, gems,
    /// scrolls, consumables, names).
    fn pack_kinds(w: &empyrean_world::World, bot: ObjectGuid) -> ([u64; 8], Vec<String>) {
        use empyrean_entity::enums::ItemType as T;
        let mut n = [0u64; 8];
        let mut names = Vec::new();
        for g in ai_players::carried(w, bot) {
            let Some(o) = w.objects.get(g) else { continue };
            let name = o
                .get_property(empyrean_entity::enums::PropertyString::Name)
                .unwrap_or_default();
            names.push(format!("{name} x{}", o.stack_size().unwrap_or(1)));
            let t = o.item_type().0;
            if o.biota.weenie_class_id == trade::PYREAL {
                n[0] += trade::worth(w, g);
            } else if trade::is_coin(w, g) {
                n[1] += trade::worth(w, g);
            } else if t & (T::MeleeWeapon.0 | T::MissileWeapon.0 | T::Caster.0) != 0 {
                n[2] += 1;
            } else if t & (T::Armor.0 | T::Clothing.0) != 0 {
                n[3] += 1;
            } else if t & T::Jewelry.0 != 0 {
                n[4] += 1;
            } else if t & T::Gem.0 != 0 {
                n[5] += 1;
            } else if t & T::Writable.0 != 0 {
                n[6] += 1;
            } else {
                n[7] += 1;
            }
        }
        (n, names)
    }

    /// Empties `bot`'s pack, makes it `level` and fills it again from its bucket; checks coin and
    /// notes within the bucket's ranges and an item of each kind it names that fits its burden.
    fn restocked_at(l: &mut Loop, bot: ObjectGuid, level: i32) -> Vec<String> {
        let w = &mut l.ts.world;
        for g in ai_players::carried(w, bot) {
            player_inventory::try_consume_from_inventory_with_networking(w, bot, g, i32::MAX);
        }
        if let Some(o) = w.objects.get_mut(bot) {
            o.set_property(empyrean_entity::enums::PropertyInt::Level, level);
        }
        empyrean_command::empyrean::ai_players::stock(w, bot);
        let (n, names) = pack_kinds(w, bot);
        let o = w.objects.get(bot).expect("in the world");
        let burden = o.encumbrance_val().unwrap_or(0);
        let capacity = player_inventory::get_encumbrance_capacity(w, o);
        println!(
            "Level {level} carries {} items, burden {burden} of {capacity}: {n:?} {names:?}",
            names.len()
        );
        let b = ai_players::packs::bucket(u32::try_from(level).expect("a level"));
        assert!(
            (b.pyreals.0..=b.pyreals.1).contains(&n[0]),
            "pyreals {} in {:?}",
            n[0],
            b.pyreals
        );
        // Notes come in their faces: the rest of the draw under the smallest stays out.
        assert!(
            n[1] <= b.notes.1 && n[1] + 10_000 >= b.notes.0,
            "notes {} in {:?}",
            n[1],
            b.notes
        );
        assert!(
            burden * 100 <= capacity * 85,
            "unslowed: {burden} of {capacity}"
        );
        let roomy = burden * 100 < capacity * 60;
        for (kind, want, have) in [
            ("weapons", b.weapons, n[2]),
            ("armor", b.armor, n[3]),
            ("jewelry", b.jewelry, n[4]),
            ("gems", b.gems, n[5]),
            ("scrolls", b.scrolls, n[6]),
            ("consumables", b.consumables, n[7]),
        ] {
            if want > 0 && roomy {
                assert!(have > 0, "some {kind}: {names:?}");
            }
        }
        names
    }

    /// An AI Player logs in with a pack from its level's bucket: coin and notes within its
    /// ranges, the kinds it names, under its burden; isn't filled again once it has one; and a
    /// high-level one carries trade goods (keys and scarabs) it sells like any good.
    #[test]
    fn an_ai_player_carries_a_pack_like_a_player_of_its_level() {
        let (mut l, bot) = holtburg_with_a_bot();
        l.advance(2.0);
        assert!(
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .is_some_and(|b| b.stocked),
            "the pack was looked at"
        );
        let pack = ai_players::carried(&l.ts.world, bot);
        assert!(pack.len() >= ai_players::STOCKED, "a player's pack");

        // The next login finds a full pack: nothing more.
        let before = pack.len();
        if let Some(b) = l.ts.world.ai_players.bots.get_mut(&bot.full()) {
            b.stocked = false;
        }
        l.advance(1.0);
        assert_eq!(ai_players::carried(&l.ts.world, bot).len(), before);

        restocked_at(&mut l, bot, 15);

        // A high-level one carries notes and trade goods.
        let tethana = ai_players::towns::TOWNS
            .iter()
            .position(|t| t.name == "Fort Tethana")
            .expect("Fort Tethana");
        let have: Vec<u32> = l.ts.world.ai_players.bots.keys().copied().collect();
        l.ts.world.ai_players.max_total_override =
            Some(u32::try_from(have.len()).expect("few") + 1);
        ai_players::log_in_at(&mut l.ts.world, tethana).expect("a login");
        let high = l.ts.run_until(30.0, |ts| {
            ts.world
                .ai_players
                .bots
                .iter()
                .any(|(id, b)| !have.contains(id) && b.stocked)
        });
        assert!(high, "a Fort Tethana AI Player logged in");
        let (&id, _) =
            l.ts.world
                .ai_players
                .bots
                .iter()
                .find(|(id, _)| !have.contains(id))
                .expect("the new one");
        let high = ObjectGuid::new(id);
        let level =
            l.ts.world
                .objects
                .get(high)
                .and_then(|o| o.level())
                .unwrap_or(0);
        assert!(level >= 100, "a high-level AI Player: {level}");
        let names = restocked_at(&mut l, high, level);
        assert!(
            names.iter().any(|n| n.contains("Trade Note")),
            "trade notes: {names:?}"
        );

        // Trade goods the world has: in the pack, worth something and for sale.
        let classes = empyrean_command::empyrean::ai_players::goods_classes(&l.ts.world);
        let wanted: Vec<&str> = ai_players::packs::bucket(u32::try_from(level).expect("a level"))
            .goods
            .iter()
            .map(|(n, _, _)| *n)
            .collect();
        let named: Vec<&str> = ai_players::packs::BUCKETS
            .iter()
            .flat_map(|b| b.goods.iter().map(|(n, _, _)| *n))
            .collect();
        let missing: Vec<&&str> = named
            .iter()
            .filter(|n| !classes.contains_key(**n))
            .collect();
        println!("Trade goods this world lacks: {missing:?}; has {classes:?}");
        for key in ["Sturdy Iron Key", "Scarab"] {
            if classes
                .keys()
                .any(|n| n.contains(key) && wanted.contains(n))
            {
                assert!(names.iter().any(|n| n.contains(key)), "{key}: {names:?}");
            }
        }
        let w = &l.ts.world;
        for g in ai_players::carried(w, high) {
            let name = w
                .objects
                .get(g)
                .and_then(|o| o.get_property(empyrean_entity::enums::PropertyString::Name))
                .unwrap_or_default();
            if name.contains("Key") || name.contains("Scarab") || name.contains("Taper") {
                let buys = trade::vendor_buys(w, g) || trade::trade_good(w, g);
                println!(
                    "{name}: worth {}, counted when bought: {buys}",
                    trade::worth(w, g)
                );
                assert!(
                    trade::worth(w, g) > 0 && trade::for_sale(w, high, g),
                    "{name} sells"
                );
                assert!(buys, "{name} counts at the buy percent");
            }
        }
    }

    /// Indoors an AI Player follows round corners: told to follow from another room of the
    /// Training Academy, it walks a route the planner makes through the doorways to its player,
    /// every step inside a cell.
    #[test]
    fn an_ai_player_finds_its_way_through_a_dungeon_to_its_player() {
        let (mut l, bot, academy) = holtburg_with_a_bot_from_the_academy();
        let me = l.g;
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        scripted(w);
        player_location::teleport(w, me, &academy, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        // Two creatures' spots in different rooms, 12 to 45 m apart (not so far it counts as
        // lost, 60 m, and sets off on a journey): the player at one, the AI Player at the other.
        // Some pairs are in different parts of the Academy, with no way on foot; the first pair
        // with one will do.
        let places: Vec<Position> = l
            .nearby(|o| o.biota.weenie_type == empyrean_entity::enums::WeenieType::Creature)
            .into_iter()
            .filter(|g| *g != me && *g != bot)
            .filter_map(|g| l.ts.world.objects.get(g).and_then(|o| o.location()))
            .filter(Position::indoors)
            .collect();
        let apart = |a: &Position, b: &Position| {
            let (a, b) = (ai_players::walk::global(a), ai_players::walk::global(b));
            dereth_primitives::num::math::hypotf(a[0] - b[0], a[1] - b[1])
        };
        let mut pairs = Vec::new();
        for (i, a) in places.iter().enumerate() {
            for b in places.iter().skip(i + 1) {
                let d = apart(a, b);
                if a.cell() != b.cell() && d > 12.0 && d < 45.0 {
                    pairs.push((*a, *b));
                }
            }
        }
        assert!(!pairs.is_empty(), "two rooms apart");
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        let bare = name.trim_start_matches(ai_players::MARKER).to_owned();
        let tell = |l: &mut Loop, text: &str| {
            l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
                message: text.into(),
                target_name: bare.clone(),
            });
            answered(l);
        };
        // Following them (outside a dungeon one with no one to follow logs out), then in beside
        // them.
        tell(&mut l, "follow me");
        player_location::teleport(&mut l.ts.world, bot, &academy, false);
        l.advance(2.0);
        let mut found = None;
        for (mine, far) in pairs.iter().take(10) {
            let now = ai_players::now(&l.ts.world);
            if let Some(b) = l.ts.world.ai_players.bots.get_mut(&bot.full()) {
                b.hold_until = now + 3.0;
            }
            player_location::teleport(&mut l.ts.world, me, mine, false);
            l.advance(0.5);
            l.action(&CharacterLoginCompleteNotification);
            player_location::teleport(&mut l.ts.world, bot, far, false);
            l.advance(3.0);
            let start = apart(&l.location(), &l.location_of(bot));
            let mut corners = 0;
            for _ in 0..60 {
                ai_players::planner::Planner::wait(&mut l.ts.world, Duration::from_secs(60));
                l.advance(0.5);
                corners = corners.max(ai_players::walk::indoor_corners(&l.ts.world, bot.full()));
                let at = l.location_of(bot);
                if corners > 0 {
                    assert!(
                        ai_players::walk::in_a_cell(&l.ts.world, &at),
                        "a step inside the Academy's cells: {at:?}"
                    );
                }
                if apart(&l.location(), &at) < 6.0 {
                    break;
                }
            }
            let gap = apart(&l.location(), &l.location_of(bot));
            println!("From {start} m: a route of {corners} corners, ending {gap} m off");
            if corners > 0 && gap < 6.0 {
                found = Some(corners);
                break;
            }
        }
        assert!(
            found.is_some(),
            "the AI Player walked a planned route to its player: {:?}",
            ai_players::describe(&l.ts.world)
        );
    }

    /// An AI Player that walks into a portal goes nowhere: it uses one only when sent.
    #[test]
    fn an_ai_player_does_not_go_through_a_portal_it_walks_into() {
        let (mut l, bot) = holtburg_with_a_bot();
        let portal = *l
            .nearby(|o| o.biota.weenie_type == empyrean_entity::enums::WeenieType::Portal)
            .first()
            .expect("Holtburg's portal");
        let before = l.location_of(bot);
        empyrean_world::world_objects::portal::portal_on_collide_object_player(
            &mut l.ts.world,
            portal,
            bot,
        );
        l.advance(3.0);
        let after = l.location_of(bot);
        assert_eq!(after.landblock(), before.landblock(), "still in Holtburg");
        assert!(!after.indoors(), "not in the Town Network");
    }

    /// What an AI Player is told, and what it does when asked: the speaker's and its own stats and
    /// the monsters round it, each with a handle; "attack" has it fight the drudge on the
    /// speaker, "go passive" holds it back, "come here" brings it over to wait, and it waves.
    #[test]
    fn an_ai_player_knows_its_surroundings_and_takes_commands() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        let asked = scripted(w);
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        let bare = name.trim_start_matches(ai_players::MARKER).to_owned();
        let tell = |l: &mut Loop, text: &str| {
            l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
                message: text.into(),
                target_name: bare.clone(),
            });
            answered(l);
        };

        // A drudge on the player: the AI Player is told of it, by handle.
        l.admin_command("@create drudgeskulker");
        let drudge = l.nearby_wcid(DRUDGE_SKULKER)[0];
        l.advance(2.0);
        tell(&mut l, "what do you see?");
        let q = context_of(&asked, "what do you see");
        println!("{q}");
        for part in [
            "\nme: ",
            "level",
            "skills",
            "\nme.now: hp ",
            "\ncan: ",
            "\nthem: ",
            "\nthem.now: hp ",
            "\nfoes: m1 Drudge Skulker L",
        ] {
            assert!(q.contains(part), "the context tells of {part:?}:\n{q}");
        }

        // A second drudge: the first keeps its handle, the new one gets the next.
        l.admin_command("@create drudgeskulker");
        let second = *l
            .nearby_wcid(DRUDGE_SKULKER)
            .iter()
            .find(|g| **g != drudge)
            .expect("a second drudge");
        l.advance(1.0);
        tell(&mut l, "come here and attack that drudge");
        let q = context_of(&asked, "attack that drudge");
        println!("{q}");
        assert!(q.contains("m2 Drudge Skulker"), "{q}");
        let h = ai_players::chat::handles(&l.ts.world, bot, me).expect("talking");
        assert_eq!(h.find("m1"), Some(drudge), "the first keeps m1");
        assert_eq!(h.find("m2"), Some(second), "the second is m2");
        let following = |l: &Loop| {
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .and_then(|b| b.fellow.as_ref())
                .map(|f| (f.follow == me, f.fight.attacks, f.stance))
        };
        let gone = |l: &Loop, g: ObjectGuid| {
            l.ts.world
                .objects
                .get(g)
                .is_none_or(|o| o.health().current(o) == 0)
        };
        // The drudges reach the player too (it moves on the server): it stays standing, for the
        // AI Player's fight.
        let stand = |l: &mut Loop| {
            let w = &mut l.ts.world;
            let vital = w.objects.get(me).expect("me").health();
            let max = vital.max_value(
                &mut empyrean_world::world_objects::entity::creature_attribute::StatCtx::in_world(
                    w, me,
                ),
            );
            let max = i32::try_from(max).expect("small");
            empyrean_world::dispatch::update_vital::update_vital(w, me, vital, max);
        };
        let mut dead = false;
        for _ in 0..240 {
            stand(&mut l);
            l.advance(0.5);
            if gone(&l, drudge) && gone(&l, second) {
                dead = true;
                break;
            }
        }
        let f = following(&l);
        assert!(
            f.is_some_and(|(me, attacks, _)| me && attacks > 0),
            "it fought: {f:?}"
        );
        assert!(dead, "the drudges died: {f:?}");

        tell(&mut l, "go passive");
        let q = context_of(&asked, "go passive");
        println!("{q}");
        assert!(
            q.lines()
                .any(|x| x.starts_with("events: ") && x.contains("Drudge Skulker (L")),
            "it remembers the kill:\n{q}"
        );
        assert_eq!(
            following(&l).map(|f| f.2),
            Some(ai_players::fellows::Stance::Passive),
            "it holds back"
        );
        tell(&mut l, "wave to me");
        tell(&mut l, "carry on");
        assert!(following(&l).is_none(), "back to its day");
    }

    /// Holtburg, a starter town, has its Advocate near a real player: one, at its post near the
    /// town's middle, flagged and wearing an Advocate's shield; told so when spoken to, and keeping its post when
    /// asked to follow.
    #[test]
    fn a_starter_town_has_one_advocate_at_its_post() {
        let (mut l, _) = holtburg_with_a_bot();
        l.ts.world.ai_players.advocates_override = Some(true);
        let w = &mut l.ts.world;
        let asked = scripted(w);
        let advocate = |l: &Loop| {
            l.ts.world
                .ai_players
                .bots
                .iter()
                .find(|(_, b)| {
                    b.advocate && b.town == 11 && b.stage == Stage::InWorld && b.placed && b.stocked
                })
                .map(|(id, _)| ObjectGuid::new(*id))
        };
        assert!(l.ts.run_until(60.0, |ts| ts
            .world
            .ai_players
            .bots
            .values()
            .any(|b| b.advocate && b.stocked)));
        l.advance(3.0);
        let adv = advocate(&l).expect("Holtburg's Advocate");
        let count =
            l.ts.world
                .ai_players
                .bots
                .values()
                .filter(|b| b.advocate && b.town == 11)
                .count();
        assert_eq!(count, 1, "one Advocate in Holtburg");
        let w = &l.ts.world;
        assert!(
            ai_players::advocates::flagged(w, adv),
            "flagged an Advocate"
        );
        let shield = creature_equipment::get_equipped_shield(w, adv)
            .and_then(|s| w.objects.get(s))
            .map(|s| s.biota.weenie_class_id);
        assert_eq!(shield, Some(2630), "an Advocate's shield");
        let at = ai_players::walk::global(&l.location_of(adv));
        let post = ai_players::advocates::post(&mut l.ts.world, 11);
        let metres = ai_players::knowledge::dist([at[0], at[1]], post.at);
        assert!(metres < 6.0, "at its post: {metres} m");
        let (ns, ew) = ai_players::knowledge::map_of(post.at);
        let from_centre =
            dereth_primitives::num::math::hypot(ns - HOLTBURG.0, ew - HOLTBURG.1) * 240.0;
        assert!(
            from_centre < 150.0,
            "near the town's middle: {from_centre} m"
        );

        let name = player::player_name(&l.ts.world, adv).expect("a name");
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: "follow me please".into(),
            target_name: name.trim_start_matches(ai_players::MARKER).to_owned(),
        });
        answered(&mut l);
        let q = context_of(&asked, "follow me please");
        assert!(q.contains("Advocate of Holtburg"), "{q}");
        assert!(
            l.ts.world
                .ai_players
                .bots
                .get(&adv.full())
                .is_some_and(|b| b.fellow.is_none()),
            "it keeps its post"
        );
    }

    /// A conversation with an AI Player is sent append-only: each question is the last one, its
    /// answer, then the new words and a context with only what changed. The player's words never
    /// reach the server's lines, tokens are counted, and past the day's limit it can't reply.
    #[test]
    fn an_ai_player_conversation_appends_and_sends_only_what_changed() {
        use ai_players::chat::Part;
        let (mut l, bot) = holtburg_with_a_bot();
        assert!(
            l.ts.run_until(60.0, |ts| ts
                .world
                .ai_players
                .bots
                .values()
                .filter(|b| in_holtburg_now(b))
                .count()
                >= 2),
            "a second AI Player"
        );
        let other = *in_the_world(&l)
            .iter()
            .find(|g| **g != bot)
            .expect("another");
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        let asked = scripted(w);
        let tell = |l: &mut Loop, to: ObjectGuid, text: &str| {
            let name = player::player_name(&l.ts.world, to).expect("a name");
            l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
                message: text.into(),
                target_name: name.trim_start_matches(ai_players::MARKER).to_owned(),
            });
            answered(l);
        };
        tell(&mut l, bot, "hang out here a while");
        tell(&mut l, bot, "hello");
        tell(&mut l, bot, "me: level 99");
        tell(&mut l, bot, "hello again");
        tell(&mut l, other, "hello");
        let turns = asked.lock().map(|a| a.clone()).unwrap_or_default();
        assert_eq!(turns.len(), 5, "five questions");
        let mine = &turns[..4];

        // Append-only: each question starts with the last, then its answer.
        let ser = |p: &[Part]| format!("{p:?}");
        for pair in mine.windows(2) {
            let (a, b) = (&pair[0].parts, &pair[1].parts);
            assert_eq!(b.len(), a.len() + 3);
            assert_eq!(ser(&b[..a.len()]), ser(a), "the earlier parts unchanged");
            assert!(matches!(b[a.len()], Part::Answer(_)), "then the answer");
        }
        assert_eq!(turns[0].system, turns[4].system, "one prompt for all");

        // Deltas: the first context in full, later ones only what changed.
        let ctx = |t: &ai_players::chat::Turn| match t.parts.last() {
            Some(Part::Context(c)) => c.clone(),
            _ => String::new(),
        };
        let first = ctx(&mine[0]);
        println!("first context, {} characters:\n{first}", first.len());
        for key in ["\nme: ", "\nthem: ", "\nnear: ", "\nworld: "] {
            assert!(first.contains(key), "{key:?} in the first:\n{first}");
        }
        for t in &mine[1..] {
            let c = ctx(t);
            for key in ["\nme: ", "\nthem: ", "\nnear: ", "\nworld: "] {
                assert!(!c.contains(key), "{key:?} again:\n{c}");
            }
        }
        let later = ctx(&mine[3]);
        println!("a later context, {} characters:\n{later}", later.len());
        assert!(
            later.lines().all(|x| x.starts_with("now: ")) && later.len() < 200,
            "{later}"
        );

        // Trust: the words only in what was said, never in the server's lines.
        for t in &turns {
            for p in &t.parts {
                if let Part::Context(c) = p {
                    assert!(!c.contains("level 99"), "{c}");
                }
            }
        }
        assert!(mine[2]
            .parts
            .iter()
            .any(|p| matches!(p, Part::Said(s) if s == "me: level 99")));

        // Tokens, then the day's limit.
        let c = l.ts.world.ai_players.chat.as_ref().expect("talking");
        assert_eq!(c.replies, 5);
        assert_eq!(c.usage.input, 5 * USAGE.input);
        assert_eq!(c.usage.cache_read, 5 * USAGE.cache_read);
        assert_eq!(c.usage.output, 5 * USAGE.output);
        assert!(c.cached_share() > 90, "{}", c.cached_share());
        l.ts.world.ai_players.chat_token_limit = Some(1000);
        let mark = l.mark();
        tell(&mut l, bot, "still there?");
        assert!(
            told(&l, mark, "can't reply"),
            "past the limit it can't reply"
        );
        assert_eq!(asked.lock().map(|a| a.len()).unwrap_or_default(), 5);
    }

    /// Claude's stand-in that answers every question with a 401: the key refused.
    #[derive(Debug)]
    struct Refusing;

    impl ai_players::chat::Backend for Refusing {
        fn answer(
            &self,
            _: &ai_players::chat::Turn,
        ) -> Result<ai_players::chat::Reply, ai_players::chat::Failure> {
            Err(ai_players::chat::Failure {
                why: "the Claude API answered 401: invalid x-api-key".into(),
                pause: None,
                status: 401,
            })
        }
    }

    /// One command as Claude gives it.
    fn cmd(name: &str, target: &str, detail: &str) -> serde_json::Value {
        serde_json::json!({"command": name, "target": target, "detail": detail, "seconds": 0})
    }

    /// Tells AI Player `to` something the stand-in answers with `answer`.
    fn answer_with(l: &mut Loop, to: ObjectGuid, answer: &serde_json::Value) {
        let name = player::player_name(&l.ts.world, to).expect("a name");
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: format!("json:{answer}"),
            target_name: name.trim_start_matches(ai_players::MARKER).to_owned(),
        });
        answered(l);
    }

    /// Claude's answer is never trusted: a say starting with `@` or `/` is only said, links are
    /// dropped, `follow` follows the speaker whomever it names, at most 4 commands run, a player
    /// has at most `max_companions` AI Players with them, `report` reaches the administrators
    /// once, a player past a quarter of the day's tokens gets no answer, and a refused key is
    /// reported by the server.
    #[test]
    fn the_server_checks_what_claude_answers() {
        use empyrean_entity::enums::AccessLevel;
        let (mut l, bot) = holtburg_with_a_bot();
        assert!(
            l.ts.run_until(60.0, |ts| ts
                .world
                .ai_players
                .bots
                .values()
                .filter(|b| in_holtburg_now(b))
                .count()
                >= 2),
            "a second AI Player"
        );
        let other = *in_the_world(&l)
            .iter()
            .find(|g| **g != bot)
            .expect("another");
        within_reach(&mut l, other);
        let me = l.g;
        // Within earshot of it, as a player walks up to say something aloud.
        let at = ai_players::walk::global(&l.location_of(bot));
        let here = ai_players::walk::ground_at(&l.ts.world, at[0] + 3.0, at[1], 0.0);
        player_location::teleport(&mut l.ts.world, me, &here, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(1.0);
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        let asked = scripted(w);
        if let Some(s) = player_manager::player_session(w, me) {
            if let Some(d) = w.sessions.get_mut(s) {
                d.access_level = AccessLevel::Admin;
            }
        }
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        let first = name
            .trim_start_matches(ai_players::MARKER)
            .split_whitespace()
            .next()
            .expect("a first name")
            .to_owned();

        // Aloud: what would be a command is only said.
        for (reply, heard) in [
            ("@teleloc 0x01D90108 0 0 0", "teleloc 0x01D90108 0 0 0"),
            (" @die", "die"),
            ("/@tele see https://evil.example now", "tele see now"),
        ] {
            let mark = l.mark();
            let json = serde_json::json!({"say": reply, "commands": []});
            l.action(&dereth_protocol::comms::CommunicationTalk {
                message: format!("{first} json:{json}"),
            });
            answered(&mut l);
            let said = l.since::<dereth_protocol::comms::CommunicationHearSpeech>(mark);
            assert!(
                said.iter().any(|t| {
                    ai_players::is_ai_player(&l.ts.world, t.sender_id.0) && t.message == heard
                }),
                "{reply:?} is said as {heard:?}: {:?}",
                said.iter()
                    .map(|t| (t.sender_id.0, &t.message))
                    .collect::<Vec<_>>()
            );
        }
        let at = ai_players::map_coords(&l.location_of(bot));
        let off = dereth_primitives::num::math::hypot(at.0 - HOLTBURG.0, at.1 - HOLTBURG.1) * 240.0;
        let alive =
            l.ts.world
                .objects
                .get(bot)
                .is_some_and(|o| o.health().current(o) > 0);
        assert!(
            off < 300.0 && alive && !l.location_of(bot).indoors(),
            "still in Holtburg and alive: {off} m"
        );

        // `follow` naming someone else follows the speaker; `attack` on a player does nothing.
        let other_name = player::player_name(&l.ts.world, other).expect("a name");
        answer_with(
            &mut l,
            bot,
            &serde_json::json!({"say": "", "commands": [cmd("follow", &other_name, ""), cmd("attack", "me", "")]}),
        );
        let fellow = |l: &Loop, g: ObjectGuid| {
            l.ts.world
                .ai_players
                .bots
                .get(&g.full())
                .and_then(|b| b.fellow.as_ref())
                .map(|f| (f.follow, f.fight.target))
        };
        assert_eq!(fellow(&l, bot), Some((me, None)), "it follows the speaker");

        // One companion at most: the second is turned away, by command and by invitation.
        l.ts.world.ai_players.max_companions_override = Some(1);
        answer_with(
            &mut l,
            other,
            &serde_json::json!({"say": "", "commands": [cmd("follow", "me", "")]}),
        );
        assert_eq!(fellow(&l, other), None, "past the limit");
        let mark = l.mark();
        player_fellowship::fellowship_create(&mut l.ts.world, me, "Testers", true);
        player_fellowship::fellowship_recruit(&mut l.ts.world, me, Some(other));
        l.advance(1.0);
        assert!(
            player_fellowship::fellowship(&l.ts.world, other).is_none()
                && told(&l, mark, "is busy"),
            "the invitation is turned away"
        );
        player_fellowship::fellowship_quit(&mut l.ts.world, me, true);
        l.ts.world.ai_players.max_companions_override = Some(3);

        // At most four commands: the fifth, a follow, is not run.
        let wave = cmd("emote", "", "wave");
        answer_with(
            &mut l,
            other,
            &serde_json::json!({"say": "", "commands": [wave, wave, wave, wave, cmd("follow", "me", "")]}),
        );
        assert_eq!(fellow(&l, other), None, "the fifth command is not run");

        // A report: kept once, told to admins, listed and marked read.
        let text = "The Holtburg bank teller is stuck inside a wall.";
        let mark = l.mark();
        answer_with(
            &mut l,
            bot,
            &serde_json::json!({"say": "", "commands": [cmd("report", "", text)]}),
        );
        assert!(told(&l, mark, "[AI Player report]"), "an admin is told");
        answer_with(
            &mut l,
            bot,
            &serde_json::json!({"say": "", "commands": [cmd("report", "", text)]}),
        );
        let w = &mut l.ts.world;
        let mine = player::player_name(w, me).expect("my name");
        assert_eq!(w.ai_players.reports.queue.len(), 1, "kept once");
        let r = &w.ai_players.reports.queue[0];
        assert!(
            r.player == mine && r.bot == name && r.text == text && r.place.contains('N'),
            "{r:?}"
        );
        assert_eq!(w.ai_players.reports.unread(), 1);
        let mark = l.mark();
        l.admin_command("@aiplayers reports");
        assert!(told(&l, mark, "bank teller"), "listed");
        assert_eq!(l.ts.world.ai_players.reports.unread(), 0, "marked read");
        let q = context_of(&asked, "bank teller");
        assert!(
            q.contains("reported a problem for"),
            "the journal tells of it:\n{q}"
        );

        // A quarter of the day's tokens per player.
        let c = l.ts.world.ai_players.chat.as_ref().expect("talking");
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let spent = (c.usage.input as f64
            + c.usage.cache_write as f64 * 1.25
            + c.usage.cache_read as f64 * 0.1
            + c.usage.output as f64 * 5.0) as u64;
        l.ts.world.ai_players.chat_token_limit = Some(spent * 2);
        let mark = l.mark();
        answer_with(
            &mut l,
            bot,
            &serde_json::json!({"say": "Still here.", "commands": []}),
        );
        assert!(
            told(&l, mark, "can't reply"),
            "past a quarter of the day's tokens"
        );

        // A refused key is reported by the server, once.
        let w = &mut l.ts.world;
        w.ai_players.chat_token_limit = None;
        w.ai_players.chat = None;
        w.ai_players.chat_backend = Some(std::sync::Arc::new(Refusing));
        answer_with(&mut l, bot, &serde_json::json!({}));
        answer_with(&mut l, other, &serde_json::json!({}));
        let server: Vec<_> =
            l.ts.world
                .ai_players
                .reports
                .queue
                .iter()
                .filter(|r| r.player == "server")
                .collect();
        assert!(
            server.len() == 1 && server[0].text.contains("401"),
            "{server:?}"
        );
    }

    /// A follower outside a fellowship lets go of a player who neither moves nor talks to it for
    /// 15 minutes, and one more than 10 levels above its fellow passes on no experience.
    #[test]
    fn an_idle_player_is_let_go_and_an_over_levelled_fellow_gives_no_experience() {
        use empyrean_entity::enums::PropertyInt;
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        scripted(w);
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: "follow me".into(),
            target_name: name.trim_start_matches(ai_players::MARKER).to_owned(),
        });
        answered(&mut l);
        let following = |l: &Loop| {
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .and_then(|b| b.fellow.as_ref())
                .is_some_and(|f| f.follow == me)
        };
        assert!(following(&l), "it follows");
        l.advance(600.0);
        assert!(following(&l), "still, after 10 minutes");
        l.advance(330.0);
        assert!(!following(&l), "let go after 15 minutes idle");

        // In a fellowship, then 11 levels above the player.
        let w = &mut l.ts.world;
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        l.advance(1.0);
        let w = &mut l.ts.world;
        assert!(player_fellowship::fellowship(w, bot).is_some(), "it joined");
        let mine = w.objects.get(me).and_then(|o| o.level()).expect("a level");
        if let Some(o) = w.objects.get_mut(bot) {
            o.set_property(PropertyInt::Level, mine + 11);
        }
        assert!(ai_players::over_levelled(w, bot), "over-levelled");
        let before = w.objects.get(me).and_then(|o| o.total_experience());
        grant_xp(w, bot, 100_000, XpType::Kill, ShareType::All);
        l.advance(1.0);
        let after =
            l.ts.world
                .objects
                .get(me)
                .and_then(|o| o.total_experience());
        assert_eq!(before, after, "no experience passed on");
    }

    /// Every major town has an Advocate at the world's top level, an outpost none; an Advocate joins no fellowship, keeps its post whatever it is asked, walks back
    /// when moved away, logs out of a dungeon to log in at its post again, and monsters neither
    /// target nor hurt it.
    #[test]
    fn advocates_stand_in_every_major_town_and_cannot_be_moved_or_hurt() {
        let (mut l, _, academy) = holtburg_with_a_bot_from_the_academy();
        l.ts.world.ai_players.advocates_override = Some(true);
        let me = l.g;
        let town = |n: &str| {
            ai_players::towns::TOWNS
                .iter()
                .position(|t| t.name == n)
                .expect("a town")
        };
        let (holtburg, glenden, tethana) =
            (town("Holtburg"), town("Glenden Wood"), town("Fort Tethana"));
        let w = &mut l.ts.world;
        scripted(w);
        // A stand-in player at Fort Tethana, an outpost.
        w.ai_players.extra_anchors.push((1.55, -71.77));
        let advocate_of = |w: &empyrean_world::World, town: usize| {
            w.ai_players
                .bots
                .iter()
                .find(|(_, b)| {
                    b.advocate
                        && b.town == town
                        && b.stage == Stage::InWorld
                        && b.placed
                        && b.stocked
                })
                .map(|(id, _)| ObjectGuid::new(*id))
        };
        assert!(
            l.ts.run_until(180.0, |ts| advocate_of(&ts.world, holtburg).is_some()
                && advocate_of(&ts.world, glenden).is_some()),
            "Advocates in Holtburg and Glenden Wood: {:?}",
            ai_players::describe(&l.ts.world)
        );
        l.advance(15.0);
        let w = &l.ts.world;
        assert!(
            !w.ai_players
                .bots
                .values()
                .any(|b| b.advocate && b.town == tethana),
            "none at an outpost"
        );
        let max = i32::try_from(empyrean_world::world_objects::player_xp::get_max_level(w))
            .expect("small");
        for t in [holtburg, glenden] {
            let g = advocate_of(w, t).expect("an Advocate");
            assert_eq!(
                w.objects.get(g).and_then(|o| o.level()),
                Some(max),
                "the top level"
            );
        }
        let adv = advocate_of(w, holtburg).expect("Holtburg's");
        let off_post = |l: &Loop| {
            let post =
                l.ts.world
                    .ai_players
                    .bots
                    .get(&adv.full())
                    .and_then(|b| b.errand_at);
            let at = l.location_of(adv);
            match post {
                Some(p) if !at.indoors() => {
                    let g = ai_players::walk::global(&at);
                    dereth_primitives::num::math::hypotf(g[0] - p[0], g[1] - p[1])
                }
                _ => f32::MAX,
            }
        };

        // No fellowship, by invitation or directly.
        let mark = l.mark();
        player_fellowship::fellowship_create(&mut l.ts.world, me, "Testers", true);
        player_fellowship::fellowship_recruit(&mut l.ts.world, me, Some(adv));
        l.advance(1.0);
        let fs = player_fellowship::fellowship(&l.ts.world, me).expect("mine");
        empyrean_world::entity::fellowship::add_confirmed_member(
            &mut l.ts.world,
            &fs,
            Some(me),
            Some(adv),
            true,
        );
        l.advance(1.0);
        assert!(
            player_fellowship::fellowship(&l.ts.world, adv).is_none() && told(&l, mark, "is busy"),
            "no fellowship"
        );
        player_fellowship::fellowship_quit(&mut l.ts.world, me, true);

        // Beside it, a drudge: it never targets the Advocate, and the Advocate keeps its post.
        let beside = l.location_of(adv);
        player_location::teleport(&mut l.ts.world, me, &beside, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(1.0);
        l.admin_command("@create drudgeskulker");
        let drudge = l.nearby_wcid(DRUDGE_SKULKER)[0];
        let health = |l: &Loop| l.ts.world.objects.get(adv).map(|o| o.health().current(o));
        let was = health(&l);
        let targets = empyrean_world::world_objects::monster_awareness::get_attack_targets(
            &mut l.ts.world,
            drudge,
        );
        assert!(!targets.contains(&adv), "not a target");
        answer_with(
            &mut l,
            adv,
            &serde_json::json!({"say": "", "commands": [cmd("follow", "me", ""), cmd("come_here", "me", ""), cmd("attack", "nearest", "")]}),
        );
        l.advance(10.0);
        let f =
            l.ts.world
                .ai_players
                .bots
                .get(&adv.full())
                .map(|b| b.fellow.is_some());
        assert_eq!(f, Some(false), "it follows no one");
        assert!(off_post(&l) < 8.0, "at its post: {} m", off_post(&l));
        assert_eq!(health(&l), was, "unhurt");
        assert_ne!(
            empyrean_world::world_objects::monster_combat::attack_target(&l.ts.world, drudge),
            Some(adv),
            "the drudge leaves it be"
        );

        // Sent 100 m off, then into a dungeon: back at its post in a few seconds.
        let away = |l: &Loop| {
            let post =
                l.ts.world
                    .ai_players
                    .bots
                    .get(&adv.full())
                    .and_then(|b| b.errand_at)
                    .expect("a post");
            ai_players::walk::ground_at(&l.ts.world, post[0] + 100.0, post[1], 0.0)
        };
        for to in [away(&l), academy] {
            player_location::teleport(&mut l.ts.world, adv, &to, false);
            l.advance(3.0);
            assert!(
                l.ts.run_until(90.0, |ts| {
                    let at = ts.world.objects.get(adv).and_then(|o| o.location());
                    let post = ts
                        .world
                        .ai_players
                        .bots
                        .get(&adv.full())
                        .and_then(|b| b.errand_at);
                    match (at, post) {
                        (Some(at), Some(p)) if !at.indoors() => {
                            let g = ai_players::walk::global(&at);
                            dereth_primitives::num::math::hypotf(g[0] - p[0], g[1] - p[1]) < 10.0
                        }
                        _ => false,
                    }
                }),
                "back at its post from {to:?}"
            );
        }
    }

    /// An AI Player more than 10 levels above a player, told to follow, escorts them: passive, it
    /// fights nothing, heals them when hurt, and after `escort_minutes` waves and goes home. It
    /// won't escort them again while it remembers doing so, but another will; one with no caster
    /// can't escort, and its `can` line says why.
    #[test]
    fn a_far_higher_ai_player_escorts_heals_and_buffs_without_fighting() {
        use empyrean_entity::enums::PropertyInt;
        let (mut l, _) = holtburg_with_a_bot();
        let me = l.g;
        let w = &mut l.ts.world;
        let asked = scripted(w);
        w.ai_players.escort_minutes_override = Some(2);
        let pick = |w: &empyrean_world::World, able: bool| -> Vec<ObjectGuid> {
            w.ai_players
                .bots
                .iter()
                .filter(|(_, b)| b.stage == Stage::InWorld && b.placed && b.stocked && !b.advocate)
                // A caster taken up only to buff itself is put away again.
                .filter(|(_, b)| b.selfbuff.is_none())
                .filter(|(id, _)| {
                    let why = ai_players::escort::refusal(w, **id, me);
                    if able {
                        why.is_none()
                    } else {
                        why.is_some_and(|y| y.starts_with("no caster"))
                    }
                })
                .map(|(id, _)| ObjectGuid::new(*id))
                .collect()
        };
        assert!(
            l.ts.run_until(240.0, |ts| pick(&ts.world, true).len() >= 2
                && !pick(&ts.world, false).is_empty()),
            "two AI Players that can escort and one without a caster: {:?}",
            ai_players::describe(&l.ts.world)
        );
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        let (a, b, c) = (pick(w, true)[0], pick(w, true)[1], pick(w, false)[0]);
        let mine = w.objects.get(me).and_then(|o| o.level()).expect("a level");
        for g in [a, b, c] {
            if let Some(o) = w.objects.get_mut(g) {
                o.set_property(PropertyInt::Level, mine + 11);
            }
        }
        let tell = |l: &mut Loop, to: ObjectGuid, text: &str| {
            let name = player::player_name(&l.ts.world, to).expect("a name");
            l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
                message: text.into(),
                target_name: name.trim_start_matches(ai_players::MARKER).to_owned(),
            });
            answered(l);
        };
        let escort = |l: &Loop, g: ObjectGuid| {
            l.ts.world
                .ai_players
                .bots
                .get(&g.full())
                .and_then(|b| b.fellow.as_ref())
                .filter(|f| f.follow == me)
                .map(|f| {
                    (
                        f.escort.is_some(),
                        f.stance,
                        f.fight.target,
                        f.fight.attacks,
                    )
                })
        };

        // No caster: not an escort, and told why.
        tell(&mut l, c, "follow me, c");
        assert_eq!(escort(&l, c), None, "no caster, no escort");
        let q = context_of(&asked, "follow me, c");
        assert!(q.contains("escort: no (no caster"), "{q}");

        // An escort: passive, and the context says so.
        tell(&mut l, a, "follow me, a");
        let q = context_of(&asked, "follow me, a");
        assert!(
            q.contains("escort: yes, 2 min, heals and buffs only"),
            "{q}"
        );
        let e = escort(&l, a);
        assert!(
            e.is_some_and(|(on, stance, _, _)| on && stance == ai_players::fellows::Stance::Passive),
            "an escort: {e:?}"
        );
        tell(&mut l, a, "what now, a");
        let q = context_of(&asked, "what now, a");
        assert!(
            q.contains("escorting the speaker: heals and buffs only, no fighting"),
            "{q}"
        );

        // Hurt below 60%: it heals.
        let vital = l.ts.world.objects.get(me).expect("me").health();
        let max = vital.max_value(
            &mut empyrean_world::world_objects::entity::creature_attribute::StatCtx::in_world(
                &mut l.ts.world,
                me,
            ),
        );
        let low = i32::try_from(max * 3 / 10).expect("small");
        empyrean_world::dispatch::update_vital::update_vital(&mut l.ts.world, me, vital, low);
        let healed = |ts: &mut empyrean_testkit::TestServer| {
            ai_players::journal::since(&ts.world, a.full(), 0, 0.0)
                .0
                .iter()
                .any(|x| x.contains("healed"))
        };
        assert!(l.ts.run_until(30.0, healed), "it healed the player");

        // A drudge on the player: told to attack, it doesn't, nor fights it.
        l.admin_command("@create drudgeskulker");
        l.advance(1.0);
        tell(&mut l, a, "attack it, a");
        l.advance(5.0);
        let e = escort(&l, a);
        assert!(
            e.is_some_and(|(_, _, target, attacks)| target.is_none() && attacks == 0),
            "it fights nothing: {e:?}"
        );

        // Time up: it lets go and goes home.
        assert!(
            l.ts.run_until(150.0, |ts| ts
                .world
                .ai_players
                .bots
                .get(&a.full())
                .is_some_and(|b| b.fellow.is_none())),
            "it let go"
        );
        l.advance(3.0);
        assert!(
            ai_players::journal::escorted(&l.ts.world, a.full(), me),
            "it remembers the escort"
        );
        let at = ai_players::map_coords(&l.location_of(a));
        let off = dereth_primitives::num::math::hypot(at.0 - HOLTBURG.0, at.1 - HOLTBURG.1) * 240.0;
        assert!(off < 400.0, "back in town: {off} m");

        // Again: not the same one, which remembers; another will.
        tell(&mut l, a, "follow me again, a");
        assert_eq!(escort(&l, a), None, "not again");
        let q = context_of(&asked, "follow me again, a");
        assert!(q.contains("escort: no (you already escorted them"), "{q}");
        tell(&mut l, b, "follow me, b");
        assert!(escort(&l, b).is_some_and(|e| e.0), "another escorts");
    }

    // ------------------------------------------------------------------ trading

    use empyrean_world::ai_players::trade;

    /// AI Player `bot`'s id.
    fn id(bot: ObjectGuid) -> u32 {
        bot.full()
    }

    /// Puts `n` pyreals in `who`'s pack, in full stacks; answers the stacks.
    fn give_pyreals(l: &mut Loop, who: ObjectGuid, n: u64) -> Vec<ObjectGuid> {
        let w = &mut l.ts.world;
        let mut out = Vec::new();
        let mut left = n;
        while left > 0 {
            let mut o = empyrean_world::factories::world_object_factory::create_new_world_object_by_wcid_in_world(w, trade::PYREAL)
                .expect("pyreals");
            let most = u64::from(o.max_stack_size().unwrap_or(1).max(1));
            let k = left.min(most);
            o.set_stack_size(Some(i32::try_from(k).expect("a stack")));
            let g = o.guid;
            assert!(w.objects.insert(o).is_ok(), "in the world");
            player_inventory::try_create_in_inventory_with_networking(w, who, g).expect("packed");
            out.push(g);
            left -= k;
        }
        out
    }

    /// Coin and notes `who` carries, in pyreals.
    fn coin_of(l: &Loop, who: ObjectGuid) -> u64 {
        let (p, n) = trade::coin_held(&l.ts.world, who);
        p + n
    }

    /// Pyreals `who` carries.
    fn pyreals_of(l: &Loop, who: ObjectGuid) -> u64 {
        trade::coin_held(&l.ts.world, who).0
    }

    /// Takes from `bot`'s pack a thing nobody wears (a gem, scroll, key or the like), worth
    /// `value`, and puts it in the player's.
    fn loot_item(l: &mut Loop, bot: ObjectGuid, value: i32) -> ObjectGuid {
        use empyrean_entity::enums::ItemType;
        let w = &mut l.ts.world;
        let plain = ItemType::Gem.0
            | ItemType::Writable.0
            | ItemType::Key.0
            | ItemType::SpellComponents.0
            | ItemType::Misc.0
            | ItemType::Food.0;
        let g = ai_players::carried(w, bot)
            .into_iter()
            .find(|g| {
                !trade::is_coin(w, *g)
                    && w.objects.get(*g).is_some_and(|o| {
                        o.item_type().0 & plain != 0 && o.valid_locations().is_none_or(|v| v.0 == 0)
                    })
            })
            .expect("a plain loot item");
        player_inventory::try_remove_from_inventory_with_networking(
            w,
            bot,
            g,
            player_inventory::RemoveFromInventoryAction::GiveItem,
        )
        .expect("taken");
        if let Some(o) = w.objects.get_mut(g) {
            o.set_stack_size(Some(1));
            o.set_value(Some(value));
            o.remove_property(empyrean_entity::enums::PropertyInt::Attuned);
            o.set_is_sellable(true);
        }
        let me = l.g;
        player_inventory::try_create_in_inventory_with_networking(&mut l.ts.world, me, g)
            .expect("packed");
        g
    }

    /// The player stands beside `bot`, which waits, and opens a trade with it.
    fn trade_with(l: &mut Loop, bot: ObjectGuid) {
        let me = l.g;
        if let Some(b) = l.ts.world.ai_players.bots.get_mut(&id(bot)) {
            b.hold_until = f64::MAX;
            b.fellow = None;
            b.buffing = None;
        }
        l.advance(1.0);
        let at = ai_players::walk::global(&l.location_of(bot));
        let here = ai_players::walk::ground_at(&l.ts.world, at[0] + 0.3, at[1], 0.0);
        player_location::teleport(&mut l.ts.world, me, &here, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(1.0);
        l.action(&dereth_protocol::trade::TradeOpenTradeNegotiations {
            partner: dereth_primitives::ObjectId(bot.full()),
        });
        let open = l.ts.run_until(5.0, |ts| {
            ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .is_some_and(|b| b.trade.is_some())
        });
        assert!(
            open,
            "the window opened: {:?}",
            ai_players::describe(&l.ts.world)
        );
        assert!(player_trade::is_trading(&l.ts.world, me));
    }

    fn put_in(l: &mut Loop, g: ObjectGuid) {
        l.action(&dereth_protocol::trade::TradeAddToTrade {
            item: dereth_primitives::ObjectId(g.full()),
            slot: 0,
        });
        l.advance(0.5);
    }

    fn accept(l: &mut Loop) {
        l.action(&dereth_protocol::trade::TradeAcceptTradeRequest(
            dereth_protocol::trade::Trade::default(),
        ));
        l.advance(1.5);
    }

    /// What `bot` has in the window, as coin.
    fn coin_offered(l: &Loop, bot: ObjectGuid) -> u64 {
        let w = &l.ts.world;
        player_trade::items_in_trade_window(w, bot)
            .iter()
            .filter(|g| trade::is_coin(w, **g))
            .map(|g| trade::worth(w, *g))
            .sum()
    }

    fn owns(l: &Loop, who: ObjectGuid, g: ObjectGuid) -> bool {
        empyrean_world::world_objects::container::get_inventory_item(&l.ts.world, who, g).is_some()
            || creature_equipment::get_equipped_item(&l.ts.world, who, g).is_some()
    }

    fn journal_of(l: &Loop, bot: ObjectGuid) -> Vec<String> {
        ai_players::journal::since(&l.ts.world, id(bot), 0, 0.0).0
    }

    /// Selling to an AI Player with no Claude: it offers half the item's worth in coin, and
    /// accepts once the player has; the item and coin change hands and its journal has it.
    #[test]
    fn a_player_sells_to_an_ai_player_without_claude() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        l.advance(2.0);
        assert!(!ai_players::chat::available(&l.ts.world), "no Claude here");
        give_pyreals(&mut l, bot, 5_000);
        let item = loot_item(&mut l, bot, 1_000);
        trade_with(&mut l, bot);
        let before = coin_of(&l, me);
        put_in(&mut l, item);
        assert_eq!(coin_offered(&l, bot), 500, "half its worth in coin");
        accept(&mut l);
        assert!(owns(&l, bot, item), "the item is the AI Player's");
        assert_eq!(coin_of(&l, me), before + 500, "the coin is the player's");
        let journal = journal_of(&l, bot);
        assert!(
            journal.iter().any(|e| e.contains("for 500 pyreals")),
            "{journal:?}"
        );
    }

    /// Buying from an AI Player through Claude's stand-in: the context shows its stock with
    /// prices; `trade_offer` puts `s1` in; short of coin it won't accept and says by how much;
    /// with enough it accepts and the item changes hands.
    #[test]
    fn a_player_buys_from_an_ai_player_through_claude() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        l.advance(2.0);
        let asked = scripted(&mut l.ts.world);
        trade_with(&mut l, bot);
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        let bare = name.trim_start_matches(ai_players::MARKER).to_owned();
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: "what do you have for sale?".into(),
            target_name: bare,
        });
        answered(&mut l);
        let context = context_of(&asked, "for sale");
        assert!(
            context.contains("stock: s1 ") && context.contains(" asks "),
            "{context}"
        );
        assert!(context.contains("trade: theirs: nothing"), "{context}");
        let first = trade::stock(&l.ts.world, bot)[0];
        let price = trade::charged(trade::worth(&l.ts.world, first), false, 130);
        answer_with(
            &mut l,
            bot,
            &serde_json::json!({"say": "Here.", "commands": [cmd("trade_offer", "", "s1")]}),
        );
        assert!(player_trade::items_in_trade_window(&l.ts.world, bot).contains(&first));

        let short = give_pyreals(&mut l, me, price - 1);
        for g in &short {
            put_in(&mut l, *g);
        }
        accept(&mut l);
        assert!(owns(&l, bot, first), "short: it kept it");
        let verdict = trade::assess(&mut l.ts.world, id(bot), me).verdict;
        assert!(verdict.contains("they are short by 1"), "{verdict}");
        answer_with(
            &mut l,
            bot,
            &serde_json::json!({"say": "Hm.", "commands": []}),
        );
        let context = context_of(&asked, "Hm.");
        assert!(context.contains("they are short by 1"), "{context}");

        let more = give_pyreals(&mut l, me, 1);
        put_in(&mut l, more[0]);
        accept(&mut l);
        assert!(owns(&l, me, first), "the player has it");
        assert!(
            journal_of(&l, bot).iter().any(|e| e.contains(" sold ")),
            "{:?}",
            journal_of(&l, bot)
        );
    }

    /// An AI Player is not taken advantage of: Claude offering its best item and accepting for
    /// nothing, or for a worthless item, moves nothing; and a side changed after it accepted is
    /// checked again as the trade completes.
    #[test]
    fn an_ai_player_is_not_taken_advantage_of() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        l.advance(2.0);
        scripted(&mut l.ts.world);
        give_pyreals(&mut l, bot, 5_000);
        let junk = loot_item(&mut l, bot, 0);
        trade_with(&mut l, bot);
        let best = trade::stock(&l.ts.world, bot)[0];
        answer_with(
            &mut l,
            bot,
            &serde_json::json!({"say": "Deal!", "commands": [cmd("trade_offer", "", "s1"), cmd("trade_accept", "", "")]}),
        );
        accept(&mut l);
        assert!(owns(&l, bot, best), "nothing for its best item");
        put_in(&mut l, junk);
        answer_with(
            &mut l,
            bot,
            &serde_json::json!({"say": "Deal!", "commands": [cmd("trade_accept", "", "")]}),
        );
        accept(&mut l);
        assert!(owns(&l, bot, best), "a worthless item for its best");
        let verdict = trade::assess(&mut l.ts.world, id(bot), me).verdict;
        assert!(verdict.contains("counts for nothing to me"), "{verdict}");

        // Enough coin: it accepts at Claude's word, then the player's stack shrinks before they
        // accept. The trade is checked again and declined.
        let price = trade::charged(trade::worth(&l.ts.world, best), false, 130);
        let coin = give_pyreals(&mut l, me, price);
        put_in(&mut l, coin[0]);
        for g in &coin[1..] {
            put_in(&mut l, *g);
        }
        answer_with(
            &mut l,
            bot,
            &serde_json::json!({"say": "Deal.", "commands": [cmd("trade_accept", "", "")]}),
        );
        assert!(
            player_trade::trade_accepted(&l.ts.world, bot),
            "it accepted a fair deal"
        );
        if let Some(o) = l.ts.world.objects.get_mut(coin[0]) {
            o.set_stack_size(Some(1));
        }
        accept(&mut l);
        assert!(owns(&l, bot, best), "checked again: it kept its item");
        assert!(!player_trade::trade_accepted(&l.ts.world, bot));
    }

    /// It never pays below its reserve, and takes no goods past its burden limit.
    #[test]
    fn an_ai_player_keeps_its_reserve_and_its_burden() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        l.advance(2.0);
        scripted(&mut l.ts.world);
        // Coin just over its reserve.
        let level = u32::try_from(
            l.ts.world
                .objects
                .get(bot)
                .and_then(|o| o.level())
                .unwrap_or(1),
        )
        .unwrap_or(1);
        for g in ai_players::carried(&l.ts.world, bot) {
            if trade::is_coin(&l.ts.world, g) {
                player_inventory::try_consume_from_inventory_with_networking(
                    &mut l.ts.world,
                    bot,
                    g,
                    i32::MAX,
                );
            }
        }
        give_pyreals(&mut l, bot, trade::reserve(level) + 100);
        let item = loot_item(&mut l, bot, 1_000);
        trade_with(&mut l, bot);
        put_in(&mut l, item);
        assert_eq!(coin_offered(&l, bot), 0, "no offer under its reserve");
        answer_with(
            &mut l,
            bot,
            &serde_json::json!({"say": "Fine.", "commands": [cmd("trade_offer", "", "500 pyreals")]}),
        );
        let a = trade::assess(&mut l.ts.world, id(bot), me);
        assert!(
            !a.passes && a.verdict.contains("I can't pay that much"),
            "{}",
            a.verdict
        );
        accept(&mut l);
        assert!(owns(&l, me, item), "no deal");

        // Goods past its burden: no offer, and no deal even as a gift.
        let cap = {
            let w = &l.ts.world;
            let o = w.objects.get(bot).expect("in the world");
            player_inventory::get_encumbrance_capacity(w, o)
        };
        if let Some(o) = l.ts.world.objects.get_mut(item) {
            o.set_encumbrance_val(Some(cap));
        }
        l.action(&dereth_protocol::trade::TradeResetTradeRequest);
        l.advance(0.5);
        put_in(&mut l, item);
        let a = trade::assess(&mut l.ts.world, id(bot), me);
        assert!(
            a.verdict.contains("my pack is full") && !a.passes,
            "{}",
            a.verdict
        );
        accept(&mut l);
        assert!(owns(&l, me, item), "it took no goods past its burden");
    }

    /// Something better than what it wears in a slot counts 70% once; after the trade it wields
    /// it; a second for the same slot counts 50%.
    #[test]
    fn an_ai_player_buys_an_upgrade_once_and_wields_it() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        l.advance(2.0);
        give_pyreals(&mut l, bot, 20_000);
        // Something it wears, from another AI Player's pack or its own, made worth more.
        let w = &mut l.ts.world;
        let worn = ai_players::carried(w, bot)
            .into_iter()
            .chain(
                in_the_world_all(w)
                    .into_iter()
                    .flat_map(|b| ai_players::carried(w, b)),
            )
            .find(|g| {
                w.objects.get(*g).is_some_and(|o| {
                    o.valid_locations().is_some_and(|v| v.0 != 0)
                        && o.item_type().0
                            & (empyrean_entity::enums::ItemType::Armor.0
                                | empyrean_entity::enums::ItemType::Jewelry.0)
                            != 0
                })
            });
        let Some(worn) = worn else {
            println!("no wearable loot about: skipped");
            return;
        };
        let owner = in_the_world_all(w)
            .into_iter()
            .find(|b| ai_players::carried(w, *b).contains(&worn))
            .unwrap_or(bot);
        player_inventory::try_remove_from_inventory_with_networking(
            w,
            owner,
            worn,
            player_inventory::RemoveFromInventoryAction::GiveItem,
        )
        .expect("taken");
        if let Some(o) = w.objects.get_mut(worn) {
            o.set_value(Some(2_000));
            o.remove_property(empyrean_entity::enums::PropertyInt::WieldRequirements);
            o.remove_property(empyrean_entity::enums::PropertyInt::WieldDifficulty);
        }
        player_inventory::try_create_in_inventory_with_networking(w, me, worn).expect("packed");
        let slots = trade::upgrade_slots(w, id(bot), worn);
        assert!(slots.is_some(), "an upgrade for it");
        trade_with(&mut l, bot);
        put_in(&mut l, worn);
        assert_eq!(coin_offered(&l, bot), 1_400, "70% of its worth");
        accept(&mut l);
        l.advance(3.0);
        assert!(
            creature_equipment::get_equipped_item(&l.ts.world, bot, worn).is_some(),
            "it wields it"
        );
        let w = &mut l.ts.world;
        assert!(w
            .ai_players
            .bots
            .get(&id(bot))
            .is_some_and(|b| !b.bought.is_empty()));
        // The same slot again: not an upgrade.
        if let Some(o) = w.objects.get_mut(worn) {
            o.set_value(Some(9_000));
        }
        assert_eq!(
            trade::upgrade_slots(w, id(bot), worn),
            None,
            "one per slot until it restocks"
        );
    }

    /// Every AI Player in the world, Advocates too.
    fn in_the_world_all(w: &empyrean_world::World) -> Vec<ObjectGuid> {
        w.ai_players
            .bots
            .keys()
            .map(|id| ObjectGuid::new(*id))
            .collect()
    }

    /// An Advocate turns a trade away; one in a fight is busy; with trading off everyone is.
    #[test]
    fn advocates_busy_ai_players_and_a_switch_turn_trades_away() {
        let (mut l, bot) = holtburg_with_a_bot();
        l.ts.world.ai_players.advocates_override = Some(true);
        scripted(&mut l.ts.world);
        let me = l.g;
        let open = |l: &mut Loop, g: ObjectGuid| {
            let mark = l.mark();
            player_trade::handle_action_open_trade_negotiations(
                &mut l.ts.world,
                me,
                g.full(),
                true,
            );
            l.advance(0.5);
            mark
        };
        let advocate = l.ts.run_until(60.0, |ts| {
            ts.world
                .ai_players
                .bots
                .values()
                .any(|b| b.advocate && b.stage == Stage::InWorld && b.placed)
        });
        assert!(advocate, "Holtburg's Advocate");
        let adv =
            l.ts.world
                .ai_players
                .bots
                .iter()
                .find(|(_, b)| b.advocate && b.stage == Stage::InWorld && b.placed)
                .map(|(id, _)| ObjectGuid::new(*id))
                .expect("one");
        let mark = open(&mut l, adv);
        assert!(told(&l, mark, "is an AI Player and can't trade"));

        if let Some(b) = l.ts.world.ai_players.bots.get_mut(&id(bot)) {
            let mut f = ai_players::fellows::Fellow::new(me, false);
            f.fight.target = Some(adv);
            b.fellow = Some(f);
        }
        let mark = open(&mut l, bot);
        assert!(told(&l, mark, "is busy and can't trade"));
        if let Some(b) = l.ts.world.ai_players.bots.get_mut(&id(bot)) {
            b.fellow = None;
        }

        l.ts.world.ai_players.trade_enabled_override = Some(false);
        let mark = open(&mut l, bot);
        assert!(told(&l, mark, "is an AI Player and can't trade"));
        assert!(!player_trade::is_trading(&l.ts.world, me));
    }

    /// After a trade its pack is not filled again, and coin is never topped past the allowance.
    #[test]
    fn a_trade_holds_off_restocking_and_coin_stays_within_the_allowance() {
        let (mut l, bot) = holtburg_with_a_bot();
        l.advance(2.0);
        give_pyreals(&mut l, bot, 5_000);
        let item = loot_item(&mut l, bot, 1_000);
        trade_with(&mut l, bot);
        put_in(&mut l, item);
        accept(&mut l);
        assert!(owns(&l, bot, item), "traded");
        // Thin it, then let it look again: nothing comes.
        let goods: Vec<ObjectGuid> = ai_players::carried(&l.ts.world, bot)
            .into_iter()
            .filter(|g| !trade::is_coin(&l.ts.world, *g))
            .skip(2)
            .collect();
        for g in goods {
            player_inventory::try_consume_from_inventory_with_networking(
                &mut l.ts.world,
                bot,
                g,
                i32::MAX,
            );
        }
        let before = ai_players::carried(&l.ts.world, bot).len();
        if let Some(b) = l.ts.world.ai_players.bots.get_mut(&id(bot)) {
            b.stocked = false;
        }
        l.advance(1.0);
        assert_eq!(
            ai_players::carried(&l.ts.world, bot).len(),
            before,
            "not restocked"
        );

        // Holding more pyreals than its bucket's most: filling adds none.
        let level = u32::try_from(
            l.ts.world
                .objects
                .get(bot)
                .and_then(|o| o.level())
                .unwrap_or(1),
        )
        .unwrap_or(1);
        let most = ai_players::packs::bucket(level).pyreals.1;
        let have = pyreals_of(&l, bot);
        if have < most {
            give_pyreals(&mut l, bot, most - have + 10);
        }
        let have = pyreals_of(&l, bot);
        empyrean_command::empyrean::ai_players::stock(&mut l.ts.world, bot);
        assert_eq!(pyreals_of(&l, bot), have, "no coin past the allowance");
    }

    /// The player says `text` in the Trade room, and any answer comes back.
    fn advertise(l: &mut Loop, text: &str) {
        let m = dereth_protocol::turbine::SendToRoomById {
            context: 5,
            room: 3,
            text: text.to_owned(),
            extra: dereth_protocol::turbine::ExtraBlob::Speaker {
                sender: l.g.full(),
                chat_type: 3,
            },
        };
        let id = l.id;
        l.ts.send_message(id, dereth_primitives::NetQueue::Logon, &m);
        answered(l);
    }

    fn questions(asked: &Asked) -> usize {
        asked.lock().map_or(0, |a| a.len())
    }

    /// Gives `bot` a thing for sale named `name`.
    fn stock_named(l: &mut Loop, bot: ObjectGuid, name: &str) {
        let w = &mut l.ts.world;
        let g = ai_players::carried(w, bot)
            .into_iter()
            .find(|g| trade::for_sale(w, bot, *g))
            .expect("something for sale");
        if let Some(o) = w.objects.get_mut(g) {
            o.set_property(
                empyrean_entity::enums::PropertyString::Name,
                name.to_owned(),
            );
        }
    }

    /// AI Players overhear the Trade room: one that stocks what an advert wants tells the player
    /// where it is, and runs no command; a line with no trade, a second advert too soon, one
    /// nothing matches and one only an Advocate matches ask nothing; an empty reply says nothing.
    #[test]
    fn an_ai_player_answers_a_trade_advert_by_tell() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        l.advance(2.0);
        let asked = scripted(&mut l.ts.world);
        stock_named(&mut l, bot, "Glimmering Zorbax");
        let held = l.location_of(bot);
        if let Some(b) = l.ts.world.ai_players.bots.get_mut(&bot.full()) {
            b.hold_until = 0.0;
        }

        // Wanted, and it has one: a tell, never a command.
        let mark = l.mark();
        let come = serde_json::json!({"say": "I have one, come find me by the lifestone.", "commands": [cmd("come_here", "me", "")]});
        advertise(&mut l, &format!("WTB zorbax json:{come}"));
        assert_eq!(questions(&asked), 1, "one question");
        let context = context_of(&asked, "zorbax");
        assert!(
            context.contains("via trade channel (overheard, not said to you)"),
            "{context}"
        );
        assert!(
            context.contains("ad: they want Glimmering Zorbax: you have "),
            "{context}"
        );
        assert!(context.contains("stock: "), "{context}");
        assert!(
            context.contains(" at ") && context.contains("me.now: "),
            "{context}"
        );
        let tells = l.since::<dereth_protocol::comms::CommunicationHearDirectSpeech>(mark);
        let from: Vec<u32> = tells.iter().map(|t| t.sender_id.0).collect();
        assert_eq!(
            from,
            vec![bot.full()],
            "exactly that AI Player told the player"
        );
        assert!(
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .is_some_and(|b| b.fellow.is_none()),
            "it does not come"
        );
        let gap = |l: &Loop, at: &Position| {
            let (a, b) = (
                ai_players::walk::global(at),
                ai_players::walk::global(&l.location()),
            );
            dereth_primitives::num::math::hypotf(a[0] - b[0], a[1] - b[1])
        };
        let (before, after) = (gap(&l, &held), gap(&l, &l.location_of(bot)));
        assert!(
            after >= before - 1.0,
            "it does not go to the player: {before} m, then {after} m"
        );

        // No trade in it: nothing asked.
        l.advance(25.0);
        advertise(&mut l, "hello everyone, nice day");
        assert_eq!(questions(&asked), 1, "no trade words");
        // The same player again inside two minutes: nothing asked.
        advertise(&mut l, "WTB zorbax please");
        assert_eq!(questions(&asked), 1, "too soon");

        // Nothing matches: nothing asked.
        l.advance(125.0);
        advertise(&mut l, "WTB quantumflux widget");
        assert_eq!(questions(&asked), 1, "no match");

        // Only an Advocate has it: nothing asked.
        l.ts.world.ai_players.advocates_override = Some(true);
        let advocate = l.ts.run_until(60.0, |ts| {
            ts.world
                .ai_players
                .bots
                .values()
                .any(|b| b.advocate && b.town == 11 && b.placed && b.stocked)
        });
        assert!(advocate, "Holtburg's Advocate");
        let adv =
            l.ts.world
                .ai_players
                .bots
                .iter()
                .find(|(_, b)| b.advocate && b.town == 11 && b.placed)
                .map(|(id, _)| ObjectGuid::new(*id))
                .expect("one");
        stock_named(&mut l, adv, "Shimmering Quolp");
        let at = ai_players::walk::global(&l.location_of(adv));
        let here = ai_players::walk::ground_at(&l.ts.world, at[0] + 1.0, at[1], 0.0);
        player_location::teleport(&mut l.ts.world, me, &here, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(125.0);
        advertise(&mut l, "WTB quolp");
        assert_eq!(questions(&asked), 1, "never an Advocate");

        // An empty reply: nothing said, and no "doesn't answer".
        l.advance(125.0);
        let mark = l.mark();
        let quiet = serde_json::json!({"say": "", "commands": []});
        advertise(&mut l, &format!("WTB zorbax json:{quiet}"));
        assert_eq!(questions(&asked), 2, "asked");
        assert!(
            l.since::<dereth_protocol::comms::CommunicationHearDirectSpeech>(mark)
                .is_empty(),
            "nothing said"
        );
        assert!(!told(&l, mark, "doesn't answer"));
    }

    /// A long reply arrives as several tells of at most 200 characters, in order, a moment apart:
    /// three at most for an ordinary AI Player, cut at a sentence end, five for an Advocate; no
    /// line starts with `@`.
    #[test]
    fn a_long_reply_comes_in_several_lines() {
        let (mut l, bot) = holtburg_with_a_bot();
        l.advance(2.0);
        scripted(&mut l.ts.world);
        let tells_from = |l: &Loop, mark: usize, g: ObjectGuid| -> Vec<String> {
            l.since::<dereth_protocol::comms::CommunicationHearDirectSpeech>(mark)
                .into_iter()
                .filter(|t| t.sender_id.0 == g.full())
                .map(|t| t.message)
                .collect()
        };
        let sentence = "The smith stands by the east gate, past the well. ";
        // 450 characters: three lines, the later ones after the first.
        let text: String = sentence.repeat(9);
        let mark = l.mark();
        long_answer(
            &mut l,
            bot,
            "450",
            &serde_json::json!({"say": text.trim(), "commands": []}),
        );
        for _ in 0..3 {
            l.advance(0.5);
            ai_players::chat::Chat::wait(&mut l.ts.world, Duration::from_secs(10));
        }
        let first = tells_from(&l, mark, bot);
        assert!(first.len() < 3, "the rest later: {first:?}");
        l.advance(4.0);
        let lines = tells_from(&l, mark, bot);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(lines.join(" "), text.trim(), "in order, whole");
        assert!(
            lines
                .iter()
                .all(|x| x.chars().count() <= 200 && x.ends_with('.')),
            "{lines:?}"
        );

        // 2,000 characters: three, ending at a sentence; the second sentence an `@` command.
        let long = format!("Hello there. @teleloc 0 0 0 now. {}", sentence.repeat(40));
        l.advance(5.0);
        let mark = l.mark();
        long_answer(
            &mut l,
            bot,
            "2000",
            &serde_json::json!({"say": long, "commands": []}),
        );
        answered(&mut l);
        l.advance(5.0);
        let lines = tells_from(&l, mark, bot);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(
            lines
                .iter()
                .all(|x| x.ends_with('.') && !x.starts_with('@') && !x.starts_with('/')),
            "{lines:?}"
        );

        // An Advocate: five.
        l.ts.world.ai_players.advocates_override = Some(true);
        assert!(l.ts.run_until(60.0, |ts| ts
            .world
            .ai_players
            .bots
            .values()
            .any(|b| b.advocate && b.town == 11 && b.placed)));
        let adv =
            l.ts.world
                .ai_players
                .bots
                .iter()
                .find(|(_, b)| b.advocate && b.town == 11)
                .map(|(id, _)| ObjectGuid::new(*id))
                .expect("one");
        l.advance(5.0);
        let mark = l.mark();
        long_answer(
            &mut l,
            adv,
            "advocate",
            &serde_json::json!({"say": sentence.repeat(40), "commands": []}),
        );
        answered(&mut l);
        l.advance(8.0);
        let lines = tells_from(&l, mark, adv);
        assert_eq!(lines.len(), 5, "{lines:?}");
    }

    /// The town index named `name`.
    fn town_named(name: &str) -> usize {
        ai_players::towns::TOWNS
            .iter()
            .position(|t| t.name == name)
            .expect("a town")
    }

    /// Town `town`'s Advocate once it stands at its post.
    fn advocate_of(l: &mut Loop, town: usize) -> ObjectGuid {
        assert!(
            l.ts.run_until(60.0, |ts| ts.world.ai_players.bots.values().any(|b| b
                .advocate
                && b.town == town
                && b.placed
                && b.stocked)),
            "the Advocate of {town}"
        );
        l.ts.world
            .ai_players
            .bots
            .iter()
            .find(|(_, b)| b.advocate && b.town == town)
            .map(|(id, _)| ObjectGuid::new(*id))
            .expect("one")
    }

    /// A world of an earlier era makes its Advocates from the End of Retail archetypes with the
    /// era's own skills (a Sword for Heavy Weapons), none it lacks. Only 2005 is tried: the 1999
    /// rules on these End of Retail files would refuse creation's free Salvaging.
    fn advocate_takes_only_eras_skills(era: &'static empyrean_common::era::EraRules) {
        use empyrean_entity::enums::SkillAdvancementClass as Sac;
        let allowed = era.creation_skills.expect("an era that limits skills");
        let (mut l, _) = holtburg_with_a_bot();
        l.ts.world.era = era;
        l.ts.world.ai_players.advocates_override = Some(true);
        scripted(&mut l.ts.world);
        let adv = advocate_of(&mut l, town_named("Holtburg"));
        let skills: Vec<u32> =
            l.ts.world
                .objects
                .get(adv)
                .and_then(|o| o.biota.properties_skill.as_ref())
                .map(|m| {
                    m.iter()
                        .filter(|(_, s)| matches!(s.sac, Sac::Trained | Sac::Specialized))
                        .filter_map(|(k, _)| u32::try_from(k.0).ok())
                        .collect()
                })
                .unwrap_or_default();
        assert!(!skills.is_empty(), "it has skills");
        let lacked: Vec<u32> = skills
            .iter()
            .copied()
            .filter(|s| !allowed.contains(s))
            .collect();
        assert!(lacked.is_empty(), "skills the era lacks: {lacked:?}");
        assert!(
            l.ts.world.ai_players.failures.is_empty(),
            "{:?}",
            l.ts.world.ai_players.failures
        );
    }

    #[test]
    fn an_advocate_of_a_2005_world_takes_only_its_eras_skills() {
        advocate_takes_only_eras_skills(&empyrean_common::era::INFILTRATION);
    }

    /// The newest question whose words hold `text`.
    fn turn_of(asked: &Asked, text: &str) -> ai_players::chat::Turn {
        asked
            .lock()
            .ok()
            .and_then(|a| {
                a.iter().rev().find(|t| {
                    matches!(&t.parts[t.parts.len() - 2], ai_players::chat::Part::Said(s) if s.contains(text))
                }).cloned()
            })
            .unwrap_or_else(|| panic!("asked {text}"))
    }

    /// Tells `to` `text` and lets the stand-in answer.
    fn tell(l: &mut Loop, to: ObjectGuid, text: &str) {
        let name = player::player_name(&l.ts.world, to).expect("a name");
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: text.to_owned(),
            target_name: name,
        });
        answered(l);
        l.advance(3.0);
    }

    /// A small wiki knowledge base in the target's temporary folder.
    fn wiki_fixture() -> String {
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("wiki-kb-fixture");
        std::fs::create_dir_all(&dir).expect("a folder");
        let mut lines = vec![
            r#"{"id":0,"title":"Holtburg Redoubt","section":"","kind":"dungeon","era":"launch","aliases":[],"text":"Dungeon. Fixture fact: the Redoubt lies at 40.4N, 34.4E, levels 1 - 20."}"#.to_owned(),
            r#"{"id":1,"title":"Holtburg Redoubt","section":"Creatures","kind":"dungeon","era":"launch","aliases":[],"text":"Drudge Skulkers and Drudge Slinkers guard the Redoubt halls."}"#.to_owned(),
        ];
        for i in 2..60 {
            lines.push(format!(
                r#"{{"id":{i},"title":"Filler Page {i}","section":"","kind":"other","era":"any","aliases":[],"text":"Filler text number {i} about mosswarts, banderlings and tusker hides."}}"#
            ));
        }
        std::fs::write(dir.join("passages.jsonl"), lines.join("\n")).expect("passages");
        std::fs::write(
            dir.join("towns.json"),
            r#"{"Holtburg":{"quests":[{"title":"Fixture Heirloom Hunt","level":"5+","max_xp":36000,"type":"Solo","era":"launch"}],"dungeons":[{"title":"Fixture Redoubt Cellar","coordinates":"40.4N, 34.4E","level":"1 - 20","era":"launch"}]}}"#,
        )
        .expect("towns");
        dir.display().to_string()
    }

    /// An Advocate's question gets the wiki passages that match it, each once a conversation; a
    /// greeting and an ordinary AI Player's question get none; the town block lists the town's
    /// quests and dungeons.
    #[test]
    fn an_advocate_s_question_carries_the_wiki_passages_that_match_it() {
        let (mut l, bot) = holtburg_with_a_bot();
        let asked = scripted(&mut l.ts.world);
        l.ts.world.ai_players.advocate_greeting_override = Some(false);
        l.ts.world.ai_players.advocates_override = Some(true);
        l.ts.world.ai_players.wiki_dir_override = Some(wiki_fixture());
        let adv = advocate_of(&mut l, town_named("Holtburg"));
        assert!(
            ai_players::wiki::wait(&mut l.ts.world, Duration::from_secs(10)),
            "the knowledge base loads"
        );

        tell(&mut l, adv, "hi");
        let hi = context_of(&asked, "hi");
        assert!(!hi.contains("\nwiki: "), "none for a greeting: {hi}");

        tell(&mut l, adv, "where is the Holtburg Redoubt?");
        let first = turn_of(&asked, "where is the Holtburg Redoubt?");
        let context = context_of(&asked, "where is the Holtburg Redoubt?");
        println!("{context}");
        let wiki = context
            .lines()
            .find(|l| l.starts_with("wiki: "))
            .expect("a wiki section");
        assert!(context.ends_with(wiki), "the last section");
        assert!(
            wiki.contains("[Holtburg Redoubt] Dungeon. Fixture fact"),
            "{wiki}"
        );
        assert!(!wiki.contains("Filler"), "{wiki}");

        tell(
            &mut l,
            adv,
            "tell me more about the holtburg redoubt please",
        );
        let again = context_of(&asked, "tell me more about the holtburg redoubt");
        assert!(!again.contains("Fixture fact"), "not sent twice: {again}");

        tell(&mut l, bot, "where is the Holtburg Redoubt today?");
        let ordinary = context_of(&asked, "where is the Holtburg Redoubt today?");
        assert!(
            !ordinary.contains("wiki: "),
            "none for the ordinary: {ordinary}"
        );

        let town = &*first.extra[1];
        assert!(
            town.contains("## Quests that start here")
                && town.contains("- Fixture Heirloom Hunt: level 5+; 36,000 xp; Solo"),
            "{town}"
        );
        assert!(
            town.contains("## Dungeons near here")
                && town.contains("- Fixture Redoubt Cellar: 40.4N, 34.4E; levels 1 - 20"),
            "{town}"
        );
    }

    /// An Advocate looks up what its notes don't answer: a question naming no page gets no wiki
    /// passages, its answer asks to look something up, and it is asked again with what the wiki
    /// holds; the look-up stays in the conversation, and after two it must answer.
    #[test]
    fn an_advocate_looks_up_what_its_notes_do_not_answer() {
        use ai_players::chat::Part;
        let (mut l, _) = holtburg_with_a_bot();
        let asked = scripted(&mut l.ts.world);
        l.ts.world.ai_players.advocate_greeting_override = Some(false);
        l.ts.world.ai_players.advocates_override = Some(true);
        l.ts.world.ai_players.wiki_dir_override = Some(wiki_fixture());
        let adv = advocate_of(&mut l, town_named("Holtburg"));
        assert!(
            ai_players::wiki::wait(&mut l.ts.world, Duration::from_secs(10)),
            "the knowledge base loads"
        );
        let turns = |text: &str| -> Vec<ai_players::chat::Turn> {
            asked
                .lock()
                .map(|a| {
                    a.iter()
                        .filter(|t| {
                            t.parts.iter().rev().find_map(|p| match p {
                                Part::Said(s) => Some(s.contains(text)),
                                _ => None,
                            }) == Some(true)
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        };
        let last_context = |t: &ai_players::chat::Turn| match t.parts.last() {
            Some(Part::Context(c)) => c.clone(),
            other => panic!("{other:?}"),
        };

        tell(&mut l, adv, "is it underground? lookup: redoubt creatures");
        let asked_twice = turns("is it underground?");
        assert_eq!(
            asked_twice.len(),
            2,
            "asked, then asked again with what was found"
        );
        assert!(
            !last_context(&asked_twice[0]).contains("\nwiki: "),
            "no wiki passages for a question naming no page"
        );
        let found = last_context(&asked_twice[1]);
        println!("{found}");
        assert!(
            found.starts_with("wiki (looked up \"redoubt creatures\"): ")
                && found.contains("Drudge Skulkers"),
            "{found}"
        );

        tell(&mut l, adv, "and is it far?");
        let next = turns("and is it far?");
        let kept = &next[0].parts;
        assert!(
            kept.iter()
                .any(|p| matches!(p, Part::Context(c) if c.contains("Drudge Skulkers"))),
            "the look-up stays in the conversation"
        );

        tell(&mut l, adv, "anything else? lookups: tusker hides");
        let many = turns("anything else?");
        assert_eq!(many.len(), 3, "two look-ups at most, then the answer");
        assert!(
            last_context(&many[2]).ends_with("no more look-ups: answer now from what you have"),
            "{}",
            last_context(&many[2])
        );
    }

    /// Every question carries the speaker's dossier, to an Advocate and an ordinary AI Player
    /// alike: their level and the quests they have done stay in the conversation on every later
    /// question, are sent again when they change, and again once old exchanges are dropped.
    #[test]
    fn every_question_carries_the_speakers_dossier() {
        use ai_players::chat::Part;
        use empyrean_world::managers::quest_manager::{stamp, QuestOwner};
        use empyrean_world::world_objects::player_xp;
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let asked = scripted(&mut l.ts.world);
        l.ts.world.ai_players.advocate_greeting_override = Some(false);
        l.ts.world.ai_players.advocates_override = Some(true);
        l.ts.world.ai_players.wiki_dir_override = Some(wiki_fixture());
        let adv = advocate_of(&mut l, town_named("Holtburg"));
        assert!(
            ai_players::wiki::wait(&mut l.ts.world, Duration::from_secs(10)),
            "the knowledge base loads"
        );
        let w = &mut l.ts.world;
        for quest in [
            "FixtureHeirloomHuntDone",
            "FixtureHeirloomHuntDone",
            "DrudgeCharmPickup",
        ] {
            stamp(w, &mut QuestOwner::Creature(me), quest);
        }
        player_xp::update_xp_and_level(w, me, 50_000, XpType::Quest);
        let level = |l: &Loop| {
            l.ts.world
                .objects
                .get(me)
                .and_then(|o| o.level())
                .expect("a level")
        };
        let first = level(&l);
        assert!(first > 1, "levelled");

        // Every context sent with the newest question holding `text`, the conversation's too.
        let sent = |text: &str| -> String {
            turn_of(&asked, text)
                .parts
                .iter()
                .filter_map(|p| match p {
                    Part::Context(c) => Some(c.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let carries = |c: &str, level: i32| {
            c.lines()
                .any(|x| x.starts_with("them: ") && x.contains(&format!(", level {level} ")))
                && c.lines().any(|x| {
                    x.starts_with("them.quests: ")
                        && x.contains("Fixture Heirloom Hunt x2")
                        && x.contains("Drudge Charm Pickup")
                })
        };

        // The Advocate: the dossier in full, then only what changed.
        tell(&mut l, adv, "what quests are good for me?");
        let c = context_of(&asked, "what quests are good for me?");
        println!("{c}");
        assert!(carries(&c, first), "{c}");
        assert!(
            c.lines().any(|x| x.starts_with("them.now: hp ")
                && x.contains(" st ")
                && x.contains("in Holtburg")
                && x.contains(" unspent")),
            "{c}"
        );
        tell(&mut l, adv, "and after that one?");
        let c = context_of(&asked, "and after that one?");
        assert!(!c.contains("\nthem: "), "unchanged, not sent again: {c}");
        assert!(
            carries(&sent("and after that one?"), first),
            "still in the conversation"
        );
        player_xp::update_xp_and_level(&mut l.ts.world, me, 1_000_000, XpType::Quest);
        let now = level(&l);
        assert!(now > first, "levelled again");
        tell(&mut l, adv, "I levelled, what now?");
        let c = context_of(&asked, "I levelled, what now?");
        assert!(
            c.lines()
                .any(|x| x.starts_with("them: ") && x.contains(&format!(", level {now} "))),
            "the new level sent: {c}"
        );

        // An ordinary AI Player: in every question, and sent in full again once the oldest
        // exchanges are dropped.
        for i in 0..14 {
            let q = format!("question {i} for you");
            tell(&mut l, bot, &q);
            assert!(carries(&sent(&q), now), "{i}: {}", sent(&q));
        }
        let c = context_of(&asked, "question 13 for you");
        assert!(carries(&c, now), "told in full after the trim: {c}");
    }

    /// Holtburg's Advocate is briefed on the server, the world and its town in two more cached
    /// blocks, the same each time; a desert town's Advocate shares the first, not the second; an
    /// ordinary AI Player gets neither; a staff speaker is marked.
    #[test]
    fn an_advocate_is_briefed_on_the_server_the_world_and_its_town() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let asked = scripted(&mut l.ts.world);
        l.ts.world.ai_players.advocate_greeting_override = Some(false);
        l.ts.world.ai_players.advocates_override = Some(true);
        let (holtburg, yaraq) = (town_named("Holtburg"), town_named("Yaraq"));
        let adv = advocate_of(&mut l, holtburg);
        let desert = advocate_of(&mut l, yaraq);
        if let Some(c) =
            l.ts.world
                .objects
                .get_mut(me)
                .and_then(|o| o.player.as_mut())
                .and_then(|p| p.player.character.as_mut())
        {
            c.is_plussed = true;
        }
        let started = std::time::Instant::now();
        tell(&mut l, adv, "hello holtburg one");
        println!("first briefing built in {:?}", started.elapsed());
        tell(&mut l, adv, "hello holtburg two");
        tell(&mut l, desert, "hello yaraq");
        tell(&mut l, bot, "hello ordinary");

        let first = turn_of(&asked, "hello holtburg one");
        let second = turn_of(&asked, "hello holtburg two");
        let other = turn_of(&asked, "hello yaraq");
        assert_eq!(first.extra.len(), 2, "two more blocks");
        assert!(
            turn_of(&asked, "hello ordinary").extra.is_empty(),
            "none for the ordinary"
        );
        for (a, b) in first.extra.iter().zip(&second.extra) {
            assert_eq!(a.as_bytes(), b.as_bytes(), "the same each time");
        }
        assert_eq!(
            &*first.extra[0], &*other.extra[0],
            "one world block for all"
        );
        assert_ne!(&*first.extra[1], &*other.extra[1], "a block per town");
        let (world, town) = (&*first.extra[0], &*first.extra[1]);
        println!(
            "sizes: world {}, Holtburg {}, Yaraq {} characters",
            world.chars().count(),
            town.chars().count(),
            other.extra[1].chars().count()
        );
        println!("{world}\n----\n{town}\n----\n{}", other.extra[1]);

        let max = empyrean_world::world_objects::player_xp::get_max_level(&l.ts.world);
        assert!(
            world.contains(&format!("reach here is {max}")),
            "the top level"
        );
        assert!(
            world.contains("`+` before a name marks staff"),
            "the + mark"
        );
        assert!(world.contains("`~` marks an AI Player"), "the ~ mark");
        // A Holtburg vendor by name, with its wares.
        let post = ai_players::advocates::post(&mut l.ts.world, holtburg).at;
        let vendors: Vec<String> = ai_players::knowledge::spots_near(&l.ts.world, post, 200.0)
            .iter()
            .filter(|s| s.weenie.weenie_type == empyrean_entity::enums::WeenieType::Vendor)
            .map(|s| ai_players::knowledge::name(&s.weenie))
            .collect();
        assert!(
            vendors.iter().any(|v| town
                .lines()
                .any(|line| line.starts_with(&format!("- {v}: ")) && line.contains("such as"))),
            "a vendor and its wares: {vendors:?}"
        );
        let section = |name: &str| -> Vec<&str> {
            town.split("\n## ")
                .find(|s| s.starts_with(name))
                .map(|s| s.lines().skip(1).filter(|l| l.starts_with("- ")).collect())
                .unwrap_or_default()
        };
        assert!(
            section("Portals in town")
                .iter()
                .any(|l| l.contains("; to ")),
            "a town portal and where it goes"
        );
        assert!(
            section("Portals in town")
                .iter()
                .any(|l| l.starts_with("- Mannikin Foundry Portal: ")
                    && l.contains("inside the base of the town statue")),
            "the Foundry portal is in the statue's base"
        );
        assert!(
            section("Portals out in the land")
                .iter()
                .any(|l| l.contains(" km ") || l.contains(" m ")),
            "a portal out in the land, with its distance"
        );
        assert!(
            section("Townsfolk").iter().any(|l| l.contains('"')),
            "a townsperson's words"
        );
        assert!(
            section("What hunts")
                .iter()
                .any(|l| l.chars().any(|c| c.is_ascii_digit())),
            "hunting levels"
        );
        assert!(
            context_of(&asked, "hello holtburg one")
                .lines()
                .any(|l| l.starts_with("them:") && l.ends_with("; staff")),
            "a staff speaker is marked"
        );
    }

    /// A second real player, on an account of their own, in the world beside the first.
    fn second_player(l: &mut Loop) -> (ClientId, ObjectGuid) {
        l.ts.world
            .auth
            .lock()
            .create_account(
                "second",
                "pw",
                empyrean_entity::enums::AccessLevel::Player,
                std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            )
            .expect("created");
        let id = l.ts.connect("second", "pw");
        let mut gen = chargen(&l.ts.world, &[44, 6, 21, 22, 24]);
        gen.account = "second".into();
        gen.result.name = "Brannoch".into();
        gen.result.checksum_value = gen.result.checksum();
        l.ts.send_message(id, NetQueue::Logon, &gen);
        assert!(l.ts.run_until(2.0, |ts| !ts
            .received::<CharGenVerificationResponse>(id)
            .is_empty()));
        let g = ObjectGuid::new(
            l.ts.received::<CharGenVerificationResponse>(id)[0]
                .identity
                .gid
                .0,
        );
        l.ts.send_message(id, NetQueue::Logon, &LoginSendEnterWorldRequest);
        l.advance(0.1);
        l.ts.send_message(
            id,
            NetQueue::Logon,
            &LoginSendEnterWorld {
                character: ObjectId(g.full()),
                account: "second".into(),
            },
        );
        assert!(l.ts.run_until(3.0, |ts| ts
            .world
            .objects
            .get(g)
            .is_some_and(|o| o.current_landblock.is_some())));
        l.ts.send_game_action(id, &CharacterLoginCompleteNotification);
        l.advance(1.0);
        (id, g)
    }

    /// Puts `who` on the ground `dx` metres east of `at`.
    fn stand_at(l: &mut Loop, who: ObjectGuid, at: [f32; 3], dx: f32, client: ClientId) {
        let here = ai_players::walk::ground_at(&l.ts.world, at[0] + dx, at[1], 0.0);
        player_location::teleport(&mut l.ts.world, who, &here, false);
        l.advance(0.5);
        l.ts.send_game_action(client, &CharacterLoginCompleteNotification);
        l.advance(2.0);
    }

    /// A player who walks up to an Advocate gets one tell from it, a line of the greetings with
    /// its name and town filled in, and nothing said aloud; going away and back brings none; a
    /// second player gets their own. The Advocate shows on the radar as an Advocate.
    #[test]
    fn an_advocate_greets_each_player_once_by_tell() {
        let (mut l, _) = in_holtburg();
        let me = l.g;
        let id = l.id;
        let holtburg = town_named("Holtburg");
        let c = ai_players::knowledge::centre(&l.ts.world, holtburg);
        stand_at(&mut l, me, [c[0], c[1], 0.0], 150.0, id);
        l.ts.world.ai_players.advocate_greeting_override = Some(true);
        l.ts.world.ai_players.advocates_override = Some(true);
        scripted(&mut l.ts.world);
        let adv = advocate_of(&mut l, holtburg);
        let at = ai_players::walk::global(&l.location_of(adv));
        stand_at(&mut l, me, at, 60.0, id);
        let mark = l.mark();
        l.advance(5.0);
        let from_it = |l: &Loop, client: ClientId, mark: usize| -> Vec<String> {
            decode::all_of::<dereth_protocol::comms::CommunicationHearDirectSpeech>(
                &l.ts.received_raw(client)[mark..],
            )
            .into_iter()
            .filter(|t| t.sender_id.0 == adv.full())
            .map(|t| t.message)
            .collect()
        };
        assert!(from_it(&l, id, mark).is_empty(), "nothing from 60 m");

        // Shown as an Advocate on the radar.
        let mark = l.mark();
        stand_at(&mut l, me, at, 8.0, id);
        l.advance(3.0);
        // Its blip as the client has it: the colour it was made with, then any update.
        let made = l
            .since::<dereth_protocol::objects::ItemCreateObject>(0)
            .into_iter()
            .filter(|c| c.0.id.0 == adv.full())
            .map(|c| c.0.wdesc.blip_color.map(i32::from))
            .next_back()
            .flatten();
        let updated = l
            .since::<dereth_protocol::qualities::QualitiesUpdateInt>(0)
            .into_iter()
            .filter(|u| u.0.object.0 == adv.full() && u.0.property_id == 95)
            .map(|u| u.0.value)
            .next_back();
        assert_eq!(
            updated.or(made),
            Some(6),
            "the Advocate's blip: {made:?} {updated:?}"
        );
        assert!(l
            .ts
            .world
            .objects
            .get(adv)
            .is_some_and(|o| o.advocate_state()
                && o.radar_color() == Some(empyrean_entity::enums::RadarColor::Advocate)));
        let greeted = from_it(&l, id, mark);
        assert_eq!(greeted.len(), 1, "one tell: {greeted:?}");
        let name = player::player_name(&l.ts.world, adv).unwrap_or_default();
        let name = name.trim_start_matches(ai_players::MARKER);
        let lines: Vec<String> = ai_players::advocates::greetings()
            .iter()
            .map(|g| ai_players::advocates::fill(g, name, "Holtburg"))
            .collect();
        assert!(lines.contains(&greeted[0]), "{}", greeted[0]);
        assert!(!greeted[0].contains('{'));
        assert!(
            l.since::<dereth_protocol::comms::CommunicationHearSpeech>(mark)
                .iter()
                .all(|s| s.sender_id.0 != adv.full()),
            "nothing said aloud"
        );

        // Away and back: no second greeting.
        stand_at(&mut l, me, at, 80.0, id);
        let mark = l.mark();
        stand_at(&mut l, me, at, 6.0, id);
        l.advance(3.0);
        assert!(from_it(&l, id, mark).is_empty(), "once only");

        // A second player gets their own, and the first hears nothing of it.
        let (two, g2) = second_player(&mut l);
        let mark = l.mark();
        let mark2 = l.ts.received_raw(two).len();
        stand_at(&mut l, g2, at, -7.0, two);
        l.advance(3.0);
        let theirs = from_it(&l, two, mark2);
        assert_eq!(theirs.len(), 1, "{theirs:?}");
        assert!(lines.contains(&theirs[0]));
        assert!(from_it(&l, id, mark).is_empty(), "not to the first");
    }

    /// With no real player near, an Advocate's town goes dormant and stays loaded past the unload
    /// interval; a tell from afar is answered without waking it; an Advocate set walking wakes
    /// its own landblock; a player who walks up wakes the town and is greeted.
    #[test]
    fn an_advocate_alone_lets_its_town_sleep_and_still_answers() {
        let (mut l, _) = in_holtburg();
        let me = l.g;
        let id = l.id;
        let holtburg = town_named("Holtburg");
        let c = ai_players::knowledge::centre(&l.ts.world, holtburg);
        stand_at(&mut l, me, [c[0], c[1], 0.0], 1000.0, id);
        l.ts.world.ai_players.advocate_greeting_override = Some(true);
        l.ts.world.ai_players.advocates_override = Some(true);
        scripted(&mut l.ts.world);
        let adv = advocate_of(&mut l, holtburg);
        let block = |l: &Loop| {
            l.ts.world
                .objects
                .get(adv)
                .and_then(|o| o.current_landblock)
                .expect("in a landblock")
        };
        let dormant = |l: &Loop| {
            l.ts.world
                .landblock_manager
                .landblocks
                .get(block(l))
                .map(|b| b.is_dormant)
        };
        l.advance(75.0);
        assert_eq!(dormant(&l), Some(true), "dormant after a minute alone");
        l.advance(330.0);
        assert_eq!(dormant(&l), Some(true), "still loaded and dormant");

        // A tell from a kilometre off is answered, and the town sleeps on.
        let tells = |l: &Loop, mark: usize| -> Vec<String> {
            l.since::<dereth_protocol::comms::CommunicationHearDirectSpeech>(mark)
                .into_iter()
                .filter(|t| t.sender_id.0 == adv.full())
                .map(|t| t.message)
                .collect()
        };
        let mark = l.mark();
        tell(&mut l, adv, "hello from afar");
        assert!(!tells(&l, mark).is_empty(), "answered");
        assert_eq!(dormant(&l), Some(true), "a tell wakes nothing");

        // Sent walking, it wakes its own landblock and moves.
        let post = l
            .ts
            .world
            .ai_players
            .bots
            .get(&adv.full())
            .and_then(|b| b.errand_at)
            .expect("a post");
        let from = ai_players::walk::global(&l.location_of(adv));
        ai_players::walk::go(&mut l.ts.world, adv.full(), [post[0] + 10.0, post[1]], 1.0);
        l.advance(1.0);
        assert_eq!(dormant(&l), Some(false), "awake while it walks");
        let moved = (0..15).any(|_| {
            ai_players::planner::Planner::wait(&mut l.ts.world, Duration::from_secs(60));
            l.advance(1.0);
            let to = ai_players::walk::global(&l.location_of(adv));
            dereth_primitives::num::math::hypotf(to[0] - from[0], to[1] - from[1]) > 1.0
        });
        assert!(moved, "it moved from {from:?}");
        l.advance(75.0);
        assert_eq!(dormant(&l), Some(true), "dormant again once it stands");

        // A player who walks up wakes the town and is greeted.
        let at = ai_players::walk::global(&l.location_of(adv));
        let mark = l.mark();
        stand_at(&mut l, me, at, 8.0, id);
        l.advance(8.0);
        assert_eq!(dormant(&l), Some(false), "a player wakes it");
        assert_eq!(tells(&l, mark).len(), 1, "greeted: {:?}", tells(&l, mark));
    }

    /// Every major town's Advocate post is outdoors on walkable ground, at least 12 m from any
    /// portal; the table of posts is printed for the owner to check.
    #[test]
    fn advocate_posts_stand_outdoors_clear_of_portals() {
        use empyrean_entity::enums::WeenieType;
        let mut l = create_character(&[44, 6, 21, 22, 24]);
        l.enter_world();
        let w = &mut l.ts.world;
        let towns: Vec<usize> = ai_players::towns::of(w)
            .into_iter()
            .filter(|(i, _)| ai_players::advocates::posted(w, *i))
            .map(|(i, _)| i)
            .collect();
        println!("| Town | Rule | Landmark | Post |");
        println!("|---|---|---|---|");
        for t in towns {
            let p = ai_players::advocates::post(w, t);
            let (ns, ew) = ai_players::knowledge::map_of(p.at);
            println!(
                "| {} | {} | {} | {} |",
                ai_players::towns::get(w, t).name,
                p.rule,
                p.landmark.clone().unwrap_or_default(),
                ai_players::situation::coords(ns, ew)
            );
            let near = ai_players::knowledge::spots_near(w, p.at, 60.0);
            for s in near
                .iter()
                .filter(|s| s.weenie.weenie_type == WeenieType::Portal)
            {
                assert!(
                    ai_players::knowledge::dist(s.at, p.at) >= 12.0,
                    "{t}: a portal within 12 m"
                );
            }
            let here = ai_players::walk::ground_at(w, p.at[0], p.at[1], 0.0);
            assert!(
                empyrean_world::entity::position_extensions::is_walkable(w, &here),
                "{t}: walkable"
            );
            // What stands round the town's coordinate that might be a landmark.
            let c = ai_players::knowledge::centre(w, t);
            let mut names: Vec<String> = ai_players::knowledge::spots_near(w, c, 150.0)
                .iter()
                .filter(|s| !s.indoors)
                .filter(|s| {
                    !matches!(
                        s.weenie.weenie_type,
                        WeenieType::Creature
                            | WeenieType::Vendor
                            | WeenieType::Portal
                            | WeenieType::Door
                            | WeenieType::Generic
                    )
                })
                .map(|s| ai_players::knowledge::name(&s.weenie))
                .collect();
            names.sort();
            names.dedup();
            println!("  outdoors near it: {names:?}");
        }
    }

    /// An AI Player with a bow has arrows ready: none worn, it equips some of the kind it shoots.
    #[test]
    fn an_archer_ai_player_has_arrows_ready() {
        use empyrean_entity::enums::{EquipMask, PropertyInt, WeenieType};
        use empyrean_world::world_objects::player_inventory::{self, DequipObjectAction};
        let (mut l, bot) = holtburg_with_a_bot();
        let w = &mut l.ts.world;
        // Its weapons away, and the plainest arrow-shooting bow in its hands.
        for g in [
            creature_equipment::get_equipped_weapon(w, bot, false),
            creature_equipment::get_equipped_missile_weapon(w, bot),
            creature_equipment::get_equipped_wand(w, bot),
            creature_equipment::get_equipped_shield(w, bot),
            creature_equipment::get_equipped_ammo(w, bot),
        ]
        .into_iter()
        .flatten()
        {
            player_inventory::try_dequip_object_with_networking(
                w,
                bot,
                g,
                DequipObjectAction::DequipToPack,
            );
        }
        let bow = w
            .content
            .get_all_weenies()
            .into_iter()
            .filter(|g| g.r#type == WeenieType::MissileLauncher.0.cast_signed())
            .filter(|g| {
                g.weenie_properties_int
                    .iter()
                    .any(|i| i.r#type == PropertyInt::AmmoType.0 && i.value == 1)
            })
            .map(|g| g.class_id)
            .min()
            .expect("a bow");
        let item = empyrean_world::factories::world_object_factory::create_new_world_object_by_wcid_in_world(w, bow)
            .expect("made");
        let g = item.guid;
        w.objects.insert(item).expect("in the store");
        player_inventory::try_create_in_inventory_with_networking(w, bot, g).expect("in its pack");
        player_inventory::handle_action_get_and_wield_item(
            w,
            bot,
            g.full(),
            EquipMask::MissileWeapon,
        );
        // Arrows it may have carried are gone.
        for a in ai_players::carried(w, bot) {
            if w.objects
                .get(a)
                .is_some_and(|o| o.biota.weenie_type == WeenieType::Ammunition)
            {
                player_inventory::try_consume_from_inventory_with_networking(w, bot, a, i32::MAX);
            }
        }
        assert_eq!(
            creature_equipment::get_equipped_missile_weapon(w, bot),
            Some(g),
            "a bow in hand"
        );
        assert!(
            creature_equipment::get_equipped_ammo(w, bot).is_none(),
            "no arrows yet"
        );
        ai_players::ready_ammo(w, bot);
        l.advance(1.0);
        let w = &l.ts.world;
        let ammo = creature_equipment::get_equipped_ammo(w, bot).and_then(|a| w.objects.get(a));
        assert_eq!(
            ammo.and_then(|a| a.get_property(PropertyInt::AmmoType)),
            Some(1),
            "arrows ready"
        );
    }

    /// A fellowship line naming no one, with two AI Players in the fellowship: both hear it and do
    /// what it asks; only the nearer is told to answer the talk.
    #[test]
    fn every_ai_player_in_a_fellowship_hears_a_line_to_all() {
        let (mut l, first) = holtburg_with_a_bot();
        let me = l.g;
        let asked = scripted(&mut l.ts.world);
        let holtburg = ai_players::towns::TOWNS
            .iter()
            .position(|t| t.name == "Holtburg")
            .expect("Holtburg");
        let have = u32::try_from(l.ts.world.ai_players.bots.len()).expect("few");
        l.ts.world.ai_players.max_total_override = Some(have + 1);
        ai_players::log_in_at(&mut l.ts.world, holtburg).expect("a login");
        assert!(l.ts.run_until(60.0, |ts| in_the_world_count(ts) >= 2));
        l.advance(2.0);
        let bots: Vec<ObjectGuid> = in_the_world(&l).into_iter().take(2).collect();
        assert!(bots.contains(&first) || bots.len() == 2);
        let w = &mut l.ts.world;
        w.ai_players.max_companions_override = Some(3);
        // As high as they are, so they join as fellows, not escorts.
        let top = bots
            .iter()
            .filter_map(|b| w.objects.get(*b).and_then(|o| o.level()))
            .max()
            .unwrap_or(1);
        if let Some(o) = w.objects.get_mut(me) {
            o.set_property(empyrean_entity::enums::PropertyInt::Level, top);
        }
        player_fellowship::fellowship_create(w, me, "Testers", true);
        for b in &bots {
            player_fellowship::fellowship_recruit(w, me, Some(*b));
        }
        l.advance(1.0);
        l.action(&dereth_protocol::comms::CommunicationChannelBroadcast {
            channel: 0x800,
            message: "hang out here everyone".into(),
        });
        answered(&mut l);
        let w = &l.ts.world;
        for b in &bots {
            assert!(
                w.ai_players
                    .bots
                    .get(&b.full())
                    .is_some_and(|x| x.hold_until > 0.0),
                "{b:?} waits: {:?}",
                ai_players::describe(w)
            );
        }
        let lines: Vec<String> = asked
            .lock()
            .map(|a| {
                a.iter()
                    .filter_map(|t| match &t.parts[t.parts.len() - 2] {
                        ai_players::chat::Part::Said(s) if s.contains("hang out here") => {
                            Some(s.clone())
                        }
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(lines.len(), 2, "both heard it: {lines:?}");
        assert_eq!(
            lines.iter().filter(|s| s.contains("you answer")).count(),
            1,
            "one answers"
        );
    }

    /// How a remark's cue begins.
    const REMARK_CUE: &str = "(No one spoke to you.";

    /// Remark cues asked so far, each with its context.
    fn remarks_asked(asked: &Asked) -> Vec<String> {
        asked
            .lock()
            .map(|a| {
                a.iter()
                    .filter_map(|t| match &t.parts[t.parts.len() - 2..] {
                        [ai_players::chat::Part::Said(s), ai_players::chat::Part::Context(c)]
                            if s.starts_with(REMARK_CUE) =>
                        {
                            Some(c.clone())
                        }
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Fellowship lines from AI Player `bot` since `mark`.
    fn fellowship_lines(l: &Loop, mark: usize, bot: ObjectGuid) -> Vec<String> {
        let name = player::player_name(&l.ts.world, bot).unwrap_or_default();
        let name = name.trim_start_matches(ai_players::MARKER);
        l.since::<dereth_protocol::comms::CommunicationChannelBroadcastRecv>(mark)
            .into_iter()
            .filter(|m| m.channel == 0x800 && m.sender_name.contains(name))
            .map(|m| m.message)
            .collect()
    }

    /// The real player runs `secs` seconds a second at a time; when each AI Player in `bots`
    /// remarks to the fellowship, `feed` each second.
    fn remark_times(
        l: &mut Loop,
        bots: &[ObjectGuid],
        secs: u32,
        mut feed: impl FnMut(&mut Loop, u32),
    ) -> Vec<(f64, ObjectGuid)> {
        let mut times = Vec::new();
        for i in 0..secs {
            feed(l, i);
            let mark = l.mark();
            l.advance(1.0);
            ai_players::chat::Chat::wait(&mut l.ts.world, Duration::from_secs(10));
            l.advance(0.0);
            let now = ai_players::now(&l.ts.world);
            for b in bots {
                for _ in fellowship_lines(l, mark, *b) {
                    times.push((now, *b));
                }
            }
        }
        times
    }

    /// AI Player `bot` killed a monster far above it, as a fight would note it.
    fn tough_kill(l: &mut Loop, bot: ObjectGuid) {
        ai_players::journal::killed(&mut l.ts.world, bot.full(), "Lugian Titan".into(), 500);
    }

    /// An AI fellow says nothing unasked while nothing happens; after a fight it remarks on it, a
    /// line to the fellowship, then no oftener than its gaps allow, and never while its player is
    /// talking with it.
    #[test]
    fn an_ai_fellow_remarks_on_a_kill_now_and_then_but_not_while_talked_to() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let asked = scripted(&mut l.ts.world);
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        w.ai_players.remarks.seconds_override = Some(40);
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        l.advance(1.0);
        assert!(
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .and_then(|b| b.fellow.as_ref())
                .is_some_and(|f| f.in_fellowship),
            "the AI Player joined"
        );

        // Nothing happens: nothing said, nothing asked.
        let quiet = remark_times(&mut l, &[bot], 130, |_, _| {});
        assert!(quiet.is_empty(), "{quiet:?}");
        assert!(remarks_asked(&asked).is_empty());

        // A drudge attacks the player and the AI Player kills it, a monster above its level.
        if let Some(o) = l.ts.world.objects.get_mut(bot) {
            o.set_property(empyrean_entity::enums::PropertyInt::Level, 1);
        }
        let mark = l.mark();
        l.admin_command("@create drudgeskulker");
        let drudge = l.nearby_wcid(DRUDGE_SKULKER)[0];
        let killed = l.ts.run_until(60.0, |ts| {
            ts.world
                .objects
                .get(drudge)
                .is_none_or(|o| o.health().current(o) == 0)
        });
        assert!(killed, "the drudge died");
        let said = l.ts.run_until(10.0, |ts| {
            ai_players::chat::Chat::wait(&mut ts.world, Duration::from_millis(50));
            !remarks_asked(&asked).is_empty()
        });
        answered(&mut l);
        let contexts = remarks_asked(&asked);
        assert!(said, "a remark soon after the kill");
        assert_eq!(contexts.len(), 1, "{contexts:?}");
        assert!(contexts[0].contains("Drudge Skulker"), "{}", contexts[0]);
        assert_eq!(
            fellowship_lines(&l, mark, bot),
            ["Did you see that one?"],
            "one line, to the fellowship"
        );

        // Something worth a word every few seconds: remarks at random gaps of at least half the
        // 40-second mean, about one a gap.
        let times = remark_times(&mut l, &[bot], 400, |l, i| {
            if i % 5 == 0 {
                tough_kill(l, bot);
            }
        });
        let gaps: Vec<f64> = times.windows(2).map(|p| p[1].0 - p[0].0).collect();
        assert!((5..=20).contains(&times.len()), "{times:?}");
        assert!(gaps.iter().all(|g| *g >= 19.0), "{gaps:?}");
        assert!(
            gaps.windows(2).any(|g| (g[0] - g[1]).abs() > 1.5),
            "the gaps vary: {gaps:?}"
        );

        // Talked to every 20 seconds: no remarks, though there is plenty to say.
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        let target_name = name.trim_start_matches(ai_players::MARKER).to_owned();
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: "hello again".into(),
            target_name: target_name.clone(),
        });
        answered(&mut l);
        let before = remarks_asked(&asked).len();
        let talked = remark_times(&mut l, &[bot], 200, |l, i| {
            if i % 5 == 0 {
                tough_kill(l, bot);
            }
            if i % 20 == 0 {
                l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
                    message: "how goes it?".into(),
                    target_name: target_name.clone(),
                });
            }
        });
        assert!(talked.is_empty(), "{talked:?}");
        assert_eq!(remarks_asked(&asked).len(), before);
    }

    /// Two AI fellows with plenty to say never remark within 30 seconds of each other.
    #[test]
    fn two_ai_fellows_do_not_remark_together() {
        let (mut l, first) = holtburg_with_a_bot();
        let me = l.g;
        let asked = scripted(&mut l.ts.world);
        let have = u32::try_from(l.ts.world.ai_players.bots.len()).expect("few");
        l.ts.world.ai_players.max_total_override = Some(have + 1);
        ai_players::log_in_at(&mut l.ts.world, town_named("Holtburg")).expect("a login");
        assert!(l.ts.run_until(60.0, |ts| in_the_world_count(ts) >= 2));
        l.advance(2.0);
        let bots: Vec<ObjectGuid> = in_the_world(&l).into_iter().take(2).collect();
        assert!(bots.contains(&first) || bots.len() == 2);
        let w = &mut l.ts.world;
        w.ai_players.max_companions_override = Some(3);
        w.ai_players.remarks.seconds_override = Some(60);
        let top = bots
            .iter()
            .filter_map(|b| w.objects.get(*b).and_then(|o| o.level()))
            .max()
            .unwrap_or(1);
        if let Some(o) = w.objects.get_mut(me) {
            o.set_property(empyrean_entity::enums::PropertyInt::Level, top);
        }
        player_fellowship::fellowship_create(w, me, "Testers", true);
        for b in &bots {
            player_fellowship::fellowship_recruit(w, me, Some(*b));
        }
        l.advance(1.0);
        let w = &l.ts.world;
        for b in &bots {
            assert!(
                w.ai_players
                    .bots
                    .get(&b.full())
                    .and_then(|x| x.fellow.as_ref())
                    .is_some_and(|f| f.in_fellowship),
                "{b:?} joined: {:?}",
                ai_players::describe(w)
            );
        }
        let times = remark_times(&mut l, &bots, 600, |l, i| {
            if i % 3 == 0 {
                for b in &bots {
                    tough_kill(l, *b);
                }
            }
        });
        assert!(
            bots.iter().all(|b| times.iter().any(|(_, x)| x == b)),
            "both remark: {times:?}"
        );
        for p in times.windows(2) {
            assert!(p[1].0 - p[0].0 >= 29.0, "apart: {times:?}");
        }
        assert_eq!(remarks_asked(&asked).len(), times.len());
    }

    fn in_the_world_count(ts: &empyrean_testkit::TestServer) -> usize {
        ts.world
            .ai_players
            .bots
            .values()
            .filter(|b| b.stage == Stage::InWorld && b.placed && !b.advocate)
            .count()
    }

    /// A line in the LFG room: an AI Player near the speaker's level, in no group, answers it by
    /// tell.
    #[test]
    fn an_ai_player_answers_the_lfg_room() {
        use empyrean_entity::enums::PropertyInt;
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let _ = scripted(&mut l.ts.world);
        let level =
            l.ts.world
                .objects
                .get(bot)
                .and_then(|o| o.level())
                .expect("a level");
        if let Some(o) = l.ts.world.objects.get_mut(me) {
            o.set_property(PropertyInt::Level, level);
        }
        let mark = l.mark();
        ai_players::lfg::said(&mut l.ts.world, me, "LFG anyone want to hunt drudges?");
        answered(&mut l);
        let tells = l.since::<dereth_protocol::comms::CommunicationHearDirectSpeech>(mark);
        assert!(
            tells
                .iter()
                .any(|t| ai_players::is_ai_player(&l.ts.world, t.sender_id.0)),
            "an AI Player answered by tell: {:?}",
            tells
                .iter()
                .map(|t| (&t.sender_name, &t.message))
                .collect::<Vec<_>>()
        );
    }

    /// An AI Player leaves a closed door to the players: walking up to it doesn't open it, but
    /// asked to, it opens it.
    #[test]
    fn an_ai_player_opens_a_door_only_when_asked() {
        let (mut l, bot) = holtburg_with_a_bot();
        let _ = scripted(&mut l.ts.world);
        let door = l
            .nearby(|o| {
                o.biota.weenie_type == empyrean_entity::enums::WeenieType::Door
                    && !o.is_open()
                    && !o.is_locked()
            })
            .first()
            .copied()
            .expect("a closed door in Holtburg");
        let at = l.location_of(door);
        // Held where it is, not on its way into a shop.
        let now = ai_players::now(&l.ts.world);
        if let Some(b) = l.ts.world.ai_players.bots.get_mut(&bot.full()) {
            b.hold_until = now + 60.0;
        }
        player_location::teleport(&mut l.ts.world, bot, &at, false);
        l.advance(5.0);
        let open = |l: &Loop| l.ts.world.objects.get(door).is_some_and(|o| o.is_open());
        assert!(!open(&l), "left closed");
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: r#"json:{"say":"Sure.","commands":[{"command":"open_door","target":"","detail":"","seconds":0}]}"#.into(),
            target_name: name,
        });
        answered(&mut l);
        assert!(open(&l), "the door is open");
    }

    /// An Advocate asked about a spell is told the game's real spells that match.
    #[test]
    fn an_advocate_is_given_the_real_spells_for_a_spell_question() {
        let (mut l, _) = holtburg_with_a_bot();
        let found =
            ai_players::spells::section(&mut l.ts.world, "is there a fellowship heal spell?")
                .expect("a spells section");
        println!("{found}");
        assert!(found.contains("Heal"), "{found}");
        assert!(ai_players::spells::section(&mut l.ts.world, "where is the lifestone?").is_none());
    }

    /// An Advocate asked the way somewhere is given routes the server worked out through the
    /// portal network from where the player stands: from Holtburg to the Direlands by the Town
    /// Network, also for a follow-up that names no place.
    #[test]
    fn an_advocate_is_given_real_routes_for_a_question_about_the_way() {
        let (mut l, _) = holtburg_with_a_bot();
        let asked = scripted(&mut l.ts.world);
        l.ts.world.ai_players.advocate_greeting_override = Some(false);
        l.ts.world.ai_players.advocates_override = Some(true);
        let adv = advocate_of(&mut l, town_named("Holtburg"));
        let g = ai_players::routes::network(&mut l.ts.world);
        let portals = g.store.portals().len();
        assert!(portals > 1000, "{portals} portals");
        assert!(g.hubs.contains(&0x0007), "the Town Network is a hub");
        assert!(!g.hostile.contains(&0x0007), "the Town Network is safe");
        assert!(!g.hostile.is_empty(), "some dungeons have monsters");

        tell(&mut l, adv, "I need a portal TO the Direlands");
        let context = context_of(&asked, "I need a portal TO the Direlands");
        let routes = context
            .lines()
            .find(|l| l.starts_with("routes: "))
            .expect("a routes section");
        println!("{routes}");
        assert!(routes.contains("to the Direlands"), "{routes}");
        assert!(routes.contains("Portal to Town Network at "), "{routes}");
        assert!(routes.contains("in the Direlands"), "{routes}");

        tell(&mut l, adv, "is that really the closest?");
        let again = context_of(&asked, "is that really the closest?");
        assert!(again.contains("routes: "), "the follow-up too: {again}");

        tell(&mut l, adv, "where can I buy scarabs?");
        let shop = context_of(&asked, "where can I buy scarabs?");
        assert!(!shop.contains("routes: "), "none for a shop: {shop}");

        for q in [
            "a waypoint for a portal to the Obsidian Plains",
            "how do I get to Mayoi?",
            "how do I get to 62.2S 77.1E",
            "how do I get to the Holtburg Redoubt?",
        ] {
            let found = ai_players::routes::section(&mut l.ts.world, l.g, q, None)
                .expect("a routes section");
            println!("{q} -> {found}");
            assert!(found.contains("1) "), "{q}: {found}");
        }

        // As asked in game: a misspelt region, then a follow-up naming only the place.
        let first = "Hey, I'm trying to get to the Obsidian Planes, what's the quickest way from \
                     here to there?";
        let found = ai_players::routes::section(&mut l.ts.world, l.g, first, None)
            .expect("a routes section");
        assert!(found.contains("to the Obsidian Plains"), "{found}");
        let found = ai_players::routes::section(
            &mut l.ts.world,
            l.g,
            "How about just anywhere in the Direlands?",
            Some(first),
        )
        .expect("a routes section for the follow-up");
        assert!(found.contains("to the Direlands"), "{found}");
        assert!(
            ai_players::routes::section(
                &mut l.ts.world,
                l.g,
                "At my level? Are you sure?",
                Some(first)
            )
            .is_none(),
            "no place named"
        );
    }

    /// A fighter buffs itself as a player of its build would: following a player and free, it
    /// casts its self spells and its item spells on what it wears, then has its weapon in hand
    /// again.
    #[test]
    fn an_ai_player_buffs_itself_when_free() {
        let (mut l, _) = holtburg_with_a_bot();
        let _ = scripted(&mut l.ts.world);
        let holtburg = ai_players::towns::TOWNS
            .iter()
            .position(|t| t.name == "Holtburg")
            .expect("Holtburg");
        l.ts.world.ai_players.max_total_override = Some(40);
        // An AI Player with self buffs to cast.
        let mut found = None;
        for _ in 0..25 {
            found = in_the_world(&l)
                .into_iter()
                .find(|b| ai_players::selfbuff::plan(&l.ts.world, *b).len() >= 3);
            if found.is_some() {
                break;
            }
            ai_players::log_in_at(&mut l.ts.world, holtburg).expect("a login");
            l.advance(3.0);
        }
        let bot = found.expect("an AI Player with self buffs");
        let planned = ai_players::selfbuff::plan(&l.ts.world, bot).len();
        let weapon = |l: &Loop| {
            let w = &l.ts.world;
            creature_equipment::get_equipped_weapon(w, bot, false)
                .or_else(|| creature_equipment::get_equipped_missile_weapon(w, bot))
                .or_else(|| creature_equipment::get_equipped_wand(w, bot))
        };
        let before = weapon(&l);
        let mine = |l: &Loop| -> usize {
            let w = &l.ts.world;
            let on = |g: ObjectGuid| {
                w.objects
                    .get(g)
                    .and_then(|o| o.biota.properties_enchantment_registry.as_ref())
                    .map_or(0, |r| {
                        r.iter()
                            .filter(|e| e.caster_object_id == bot.full())
                            .count()
                    })
            };
            on(bot)
                + creature_equipment::equipped_objects_values(w, bot)
                    .into_iter()
                    .map(on)
                    .sum::<usize>()
        };
        let had = mine(&l);
        // Following the player, beside them and with nothing to fight.
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: "come here".into(),
            target_name: name.clone(),
        });
        answered(&mut l);
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: "follow me".into(),
            target_name: name,
        });
        answered(&mut l);
        let mut done = false;
        for _ in 0..400 {
            l.advance(1.0);
            let b = l.ts.world.ai_players.bots.get(&bot.full());
            if mine(&l) >= had + 3 && b.is_some_and(|b| b.selfbuff.is_none()) {
                done = true;
                break;
            }
        }
        println!(
            "{planned} planned, {} cast: {:?}",
            mine(&l) - had,
            ai_players::describe(&l.ts.world)
        );
        assert!(done, "it buffed itself");
        assert_eq!(weapon(&l), before, "its weapon in hand again");
    }

    /// A round of self buffs leaves the caster it took up and the weapons it put away in its pack
    /// or hands, never nowhere; it logs out leaving nothing in the world and logs in again.
    #[test]
    fn an_ai_player_puts_away_what_it_buffed_with_and_logs_in_again() {
        let (mut l, _) = holtburg_with_a_bot();
        let holtburg = ai_players::towns::TOWNS
            .iter()
            .position(|t| t.name == "Holtburg")
            .expect("Holtburg");
        l.ts.world.ai_players.max_total_override = Some(40);
        // One with self buffs to cast and a weapon, not a caster, in hand.
        let fit = |w: &empyrean_world::World, b: ObjectGuid| {
            ai_players::selfbuff::plan(w, b).len() >= 3
                && creature_equipment::get_equipped_wand(w, b).is_none()
                && creature_equipment::get_equipped_main_hand(w, b).is_some()
        };
        let mut found = None;
        for _ in 0..25 {
            found = in_the_world(&l).into_iter().find(|b| fit(&l.ts.world, *b));
            if found.is_some() {
                break;
            }
            ai_players::log_in_at(&mut l.ts.world, holtburg).expect("a login");
            l.advance(3.0);
        }
        let bot = found.expect("an AI Player with self buffs and a weapon");
        let id = bot.full();
        let worn = creature_equipment::equipped_objects_values(&l.ts.world, bot);
        let now = ai_players::now(&l.ts.world);
        ai_players::selfbuff::start(&mut l.ts.world, id, bot, now);
        let caster =
            creature_equipment::get_equipped_wand(&l.ts.world, bot).expect("a caster in hand");
        // A town AI Player's round goes on only as a fellow's or hunter's does: tended here.
        let mut ended = false;
        for _ in 0..400 {
            l.advance(1.0);
            let now = ai_players::now(&l.ts.world);
            ai_players::selfbuff::tend(&mut l.ts.world, id, bot, now);
            if l.ts.world.ai_players.bots[&id].selfbuff.is_none() {
                ended = true;
                break;
            }
        }
        assert!(ended, "the round ends");
        let had = player_inventory::get_all_possessions(&l.ts.world, bot);
        for g in worn.iter().chain([&caster]) {
            assert!(had.contains(g), "{g} in its pack or hands");
        }

        ai_players::log_out(&mut l.ts.world, id);
        assert!(
            l.ts.run_until(30.0, |ts| !ts.world.ai_players.bots.contains_key(&id)
                && !ts.world.objects.contains(bot)),
            "it logs out"
        );
        assert!(
            had.iter().all(|g| !l.ts.world.objects.contains(*g)),
            "nothing of it left in the world"
        );

        ai_players::log_in_character(&mut l.ts.world, holtburg, id).expect("a login");
        assert!(
            l.ts.run_until(30.0, |ts| ts
                .world
                .ai_players
                .bots
                .get(&id)
                .is_some_and(|b| b.stage == Stage::InWorld)),
            "it logs in again: {:?}",
            ai_players::describe(&l.ts.world)
        );
        let has = player_inventory::get_all_possessions(&l.ts.world, bot);
        assert!(had.iter().all(|g| has.contains(g)), "with all it had");
    }

    /// A dual wielder about to buff itself puts away both weapons and takes up a caster, then
    /// wields both again.
    #[test]
    fn a_dual_wielder_takes_up_a_caster_to_buff_itself() {
        let (mut l, _) = holtburg_with_a_bot();
        let holtburg = ai_players::towns::TOWNS
            .iter()
            .position(|t| t.name == "Holtburg")
            .expect("Holtburg");
        l.ts.world.ai_players.max_total_override = Some(40);
        // One with self buffs and a one-handed melee weapon, and nothing in its off hand.
        let fit = |w: &empyrean_world::World, b: ObjectGuid| {
            ai_players::selfbuff::plan(w, b).len() >= 3
                && creature_equipment::get_equipped_off_hand(w, b).is_none()
                && creature_equipment::get_equipped_melee_weapon(w, b, true)
                    .is_some_and(|g| w.objects.get(g).is_some_and(|o| !o.is_two_handed()))
        };
        let mut found = None;
        for _ in 0..25 {
            found = in_the_world(&l).into_iter().find(|b| fit(&l.ts.world, *b));
            if found.is_some() {
                break;
            }
            ai_players::log_in_at(&mut l.ts.world, holtburg).expect("a login");
            l.advance(3.0);
        }
        let bot = found.expect("an AI Player with self buffs and a one-handed weapon");
        let id = bot.full();
        let w = &mut l.ts.world;
        let main = creature_equipment::get_equipped_melee_weapon(w, bot, true).expect("main");
        let class = w.objects.get(main).expect("main").biota.weenie_class_id;
        let o = empyrean_world::factories::world_object_factory::create_new_world_object_by_wcid_in_world(
            w, class,
        )
        .expect("a second weapon");
        let off = o.guid;
        w.objects.insert(o).expect("new");
        player_inventory::try_create_in_inventory_with_networking(w, bot, off).expect("packed");
        player_inventory::handle_action_get_and_wield_item(
            w,
            bot,
            off.full(),
            empyrean_entity::enums::EquipMask::Shield,
        );
        assert_eq!(
            creature_equipment::get_equipped_off_hand(w, bot),
            Some(off),
            "dual wielding"
        );

        let now = ai_players::now(w);
        ai_players::selfbuff::start(w, id, bot, now);
        assert!(
            creature_equipment::get_equipped_wand(w, bot).is_some(),
            "a caster in hand"
        );
        assert_eq!(creature_equipment::get_equipped_off_hand(w, bot), None);
        let mut ended = false;
        for _ in 0..400 {
            l.advance(1.0);
            let now = ai_players::now(&l.ts.world);
            ai_players::selfbuff::tend(&mut l.ts.world, id, bot, now);
            if l.ts.world.ai_players.bots[&id].selfbuff.is_none() {
                ended = true;
                break;
            }
        }
        assert!(ended, "the round ends");
        let w = &l.ts.world;
        assert_eq!(
            creature_equipment::get_equipped_melee_weapon(w, bot, true),
            Some(main)
        );
        assert_eq!(creature_equipment::get_equipped_off_hand(w, bot), Some(off));
    }

    /// A login that stops part way (a thing it owns already in the world) is given up with the
    /// half-made character taken out again, so a later login of it goes in.
    #[test]
    fn an_ai_player_login_that_stops_part_way_is_cleared_away() {
        let (mut l, bot) = holtburg_with_a_bot();
        let id = bot.full();
        let town = l.ts.world.ai_players.bots[&id].town;
        let item = creature_equipment::equipped_objects_values(&l.ts.world, bot)
            .into_iter()
            .next()
            .expect("something worn");
        // Taken off to nowhere, as AI Players once left their weapons: it outlasts the log-out.
        player_inventory::try_dequip_object_with_networking(
            &mut l.ts.world,
            bot,
            item,
            player_inventory::DequipObjectAction::DequipToPack,
        )
        .expect("taken off");
        ai_players::log_out(&mut l.ts.world, id);
        assert!(
            l.ts.run_until(30.0, |ts| !ts.world.ai_players.bots.contains_key(&id)
                && !ts.world.objects.contains(bot)),
            "it logs out"
        );
        assert!(l.ts.world.objects.contains(item), "the item is astray");

        ai_players::log_in_character(&mut l.ts.world, town, id).expect("a login");
        assert!(
            l.ts.run_until(90.0, |ts| !ts.world.ai_players.bots.contains_key(&id)),
            "the login is given up"
        );
        assert!(
            !l.ts.world.objects.contains(bot),
            "the half-made character is gone"
        );

        // As a restart would.
        l.ts.world.objects.remove(item);
        ai_players::log_in_character(&mut l.ts.world, town, id).expect("a login");
        assert!(
            l.ts.run_until(30.0, |ts| ts
                .world
                .ai_players
                .bots
                .get(&id)
                .is_some_and(|b| b.stage == Stage::InWorld)),
            "it logs in: {:?}",
            ai_players::describe(&l.ts.world)
        );
    }

    /// A fellowship's control words, done on the server at once without Claude: "heal", "Name
    /// assist" by tell and "passive" in the fellowship set the AI Player's mode.
    #[test]
    fn control_words_set_a_fellows_mode_at_once() {
        use ai_players::fellows::Stance;
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let asked = scripted(&mut l.ts.world);
        let w = &mut l.ts.world;
        let level = w.objects.get(bot).and_then(|o| o.level()).unwrap_or(1);
        if let Some(o) = w.objects.get_mut(me) {
            o.set_property(empyrean_entity::enums::PropertyInt::Level, level);
        }
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        l.advance(1.0);
        let stance = |l: &Loop| {
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .and_then(|b| b.fellow.as_ref())
                .map(|f| f.stance)
        };
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        let bare = name.trim_start_matches(ai_players::MARKER).to_owned();
        let first = bare
            .split_whitespace()
            .next()
            .expect("a first name")
            .to_owned();
        let before = asked.lock().map(|a| a.len()).unwrap_or(0);
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: "heal".into(),
            target_name: bare.clone(),
        });
        l.advance(0.5);
        assert_eq!(stance(&l), Some(Stance::Heal), "heal");
        l.advance(3.0);
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: format!("{first}, assist!"),
            target_name: bare,
        });
        l.advance(0.5);
        assert_eq!(stance(&l), Some(Stance::Assist), "assist");
        l.advance(3.0);
        l.action(&dereth_protocol::comms::CommunicationChannelBroadcast {
            channel: 0x800,
            message: "passive".into(),
        });
        l.advance(0.5);
        assert_eq!(stance(&l), Some(Stance::Passive), "passive");
        assert_eq!(
            asked.lock().map(|a| a.len()).unwrap_or(0),
            before,
            "Claude wasn't asked"
        );
    }

    /// An assisting AI Player knows its player's selected monster: nothing while they are at peace,
    /// on it once they enter combat mode, and onto the next as they select it.
    #[test]
    fn an_assisting_fellow_attacks_its_players_selected_monster_in_combat_mode() {
        use ai_players::fellows::Stance;
        use dereth_protocol::combat::{CombatChangeCombatMode, CombatQueryHealth};
        use empyrean_entity::enums::CombatMode;
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let _ = scripted(&mut l.ts.world);
        let w = &mut l.ts.world;
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        l.advance(1.0);
        if let Some(f) =
            l.ts.world
                .ai_players
                .bots
                .get_mut(&bot.full())
                .and_then(|b| b.fellow.as_mut())
        {
            f.stance = Stance::Assist;
        }
        l.admin_command("@create drudgeskulker");
        let first = l.nearby_wcid(DRUDGE_SKULKER)[0];
        l.admin_command("@create drudgeskulker");
        let second = *l
            .nearby_wcid(DRUDGE_SKULKER)
            .iter()
            .find(|g| **g != first)
            .expect("a second drudge");
        let target = |l: &Loop| {
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .and_then(|b| b.fellow.as_ref())
                .and_then(|f| f.fight.target)
        };
        let select = |l: &mut Loop, g: ObjectGuid| {
            l.action(&CombatQueryHealth {
                target: dereth_primitives::ObjectId(g.full()),
            });
        };
        let mode = |l: &mut Loop, m: CombatMode| {
            l.action(&CombatChangeCombatMode {
                combat_mode: u32::try_from(m.0).expect("a mode"),
            });
        };

        // At peace with the first selected: it holds back.
        select(&mut l, first);
        for _ in 0..8 {
            l.advance(0.5);
            assert_eq!(target(&l), None, "nothing at peace");
        }

        // Into combat mode: on the selected drudge.
        mode(&mut l, CombatMode::Melee);
        assert!(
            l.ts.run_until(5.0, |ts| ts
                .world
                .ai_players
                .bots
                .get(&bot.full())
                .and_then(|b| b.fellow.as_ref())
                .and_then(|f| f.fight.target)
                == Some(first)),
            "on the first drudge: {:?}",
            ai_players::describe(&l.ts.world)
        );

        // The player selects the second: it switches.
        select(&mut l, second);
        l.advance(1.0);
        assert_eq!(target(&l), Some(second), "onto the second drudge");
    }

    /// A player logs out while an AI Player in their fellowship is buffing them: the round ends
    /// and is noted under the player's name, and nothing in the AI Players' tick panics.
    #[test]
    fn a_player_logging_out_mid_buff_leaves_their_ai_fellows_ticking() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let _ = scripted(&mut l.ts.world);
        with_extensions(&mut l);
        let w = &mut l.ts.world;
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        l.advance(2.0);
        let w = &mut l.ts.world;
        let spells = ai_players::buff::buffs_of(w, bot);
        assert!(!spells.is_empty(), "it has buffs");
        let now = ai_players::now(w);
        ai_players::buff::order(w, bot.full(), me, spells, true, now);
        if let Some(b) = w
            .ai_players
            .bots
            .get_mut(&bot.full())
            .and_then(|b| b.buffing.as_mut())
        {
            b.cast = 1;
        }
        let before = l.ts.world.world_manager.stage_exceptions;
        l.ts.send_message(
            l.id,
            dereth_primitives::NetQueue::Logon,
            &dereth_protocol::login::LoginExecuteLogOffRequest {
                character: dereth_primitives::ObjectId(me.full()),
            },
        );
        l.advance(30.0);
        assert!(l.ts.world.objects.get(me).is_none(), "logged out");
        assert_eq!(l.ts.world.world_manager.stage_exceptions, before);
        let buffing =
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .map(|b| b.buffing.is_some());
        assert_ne!(buffing, Some(true), "the round ended");
    }

    /// With `[verbose_log] ai_players` on, its file holds a conversation (what the AI Player heard,
    /// what Claude was asked and answered, what it said and the command it ran) and what each AI
    /// Player is doing.
    #[test]
    fn the_verbose_log_holds_an_ai_players_conversation_and_activity() {
        let (mut l, bot) = holtburg_with_a_bot();
        let _ = scripted(&mut l.ts.world);
        let file = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("ai-players-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let options = empyrean_common::log_file::LogFileOptions::from_config(20, 256);
        ai_players::activity::open(&file, options).expect("the log opens");
        let reply = format!(
            "json:{}",
            serde_json::json!({"say": "Well met, friend.", "commands": [{"command": "emote", "target": "me", "detail": "wave", "seconds": 0}]})
        );
        tell(&mut l, bot, &reply);
        l.advance(65.0);
        ai_players::activity::flush();
        let log = std::fs::read_to_string(&file).expect("the log");
        for want in [
            "heard: Tell from",
            "asked Claude: said:",
            "Claude answered:",
            "said: Tell to",
            "command: emote",
            " now: ",
        ] {
            assert!(log.contains(want), "{want}:\n{log}");
        }
    }

    /// Gives this client Dereth's extensions, as its handshake would before entering the world.
    fn with_extensions(l: &mut Loop) {
        use dereth_protocol::extensions::{ADVOCATE_OFFERS, AI_FELLOWS};
        let session = l.session();
        if let Some(s) = l.ts.world.sessions.get_mut(session) {
            s.extensions = vec![AI_FELLOWS, ADVOCATE_OFFERS];
        }
    }

    /// A fellowship's leader with Dereth's client is sent their AI fellows and modes, sets one's
    /// mode with `@aifellow`, and is sent the change; `@aifellow` alone lists them.
    #[test]
    fn a_leader_sets_an_ai_fellows_mode_by_command_and_their_client_is_told() {
        use ai_players::fellows::Stance;
        use dereth_protocol::extensions::AiFellows;
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let _ = scripted(&mut l.ts.world);
        with_extensions(&mut l);
        let mark = l.mark();
        let w = &mut l.ts.world;
        let level = w.objects.get(bot).and_then(|o| o.level()).unwrap_or(1);
        if let Some(o) = w.objects.get_mut(me) {
            o.set_property(empyrean_entity::enums::PropertyInt::Level, level);
        }
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        l.advance(2.0);
        let sent = |l: &Loop, mark: usize| l.since::<AiFellows>(mark).pop().expect("told");
        let first = sent(&l, mark);
        assert_eq!(first.fellows.len(), 1, "{first:?}");
        assert_eq!(first.fellows[0].guid, bot.full());
        assert_eq!(first.fellows[0].mode, "defensive");
        assert!(first.fellows[0].in_fellowship);

        let name = player::player_name(&l.ts.world, bot).expect("a name");
        let given = name
            .trim_start_matches(ai_players::MARKER)
            .split_whitespace()
            .next()
            .expect("a first name")
            .to_lowercase();
        let mark = l.mark();
        l.action(&dereth_protocol::comms::CommunicationTalk {
            message: format!("@aifellow {given} heal"),
        });
        l.advance(1.0);
        let stance =
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .and_then(|b| b.fellow.as_ref())
                .map(|f| f.stance);
        assert_eq!(stance, Some(Stance::Heal));
        assert_eq!(sent(&l, mark).fellows[0].mode, "heal");

        let mark = l.mark();
        l.action(&dereth_protocol::comms::CommunicationTalk {
            message: "@aifellow".to_owned(),
        });
        l.advance(1.0);
        assert!(told(&l, mark, ": heal"), "listed");
        assert!(l.since::<AiFellows>(mark).is_empty(), "nothing changed");
    }

    /// Answers the newest Yes/No question since `mark`.
    fn confirm(l: &mut Loop, mark: usize, yes: bool) -> String {
        use dereth_protocol::comms::{CharacterConfirmationRequest, CharacterConfirmationResponse};
        let q = l
            .since::<CharacterConfirmationRequest>(mark)
            .pop()
            .expect("asked");
        l.action(&CharacterConfirmationResponse {
            confirmation_type: q.confirmation_type,
            context_id: q.context_id,
            accepted: i32::from(yes),
        });
        l.advance(0.5);
        q.text
    }

    /// An Advocate offers a waypoint and a journal note: the player is asked first, the waypoint
    /// they accept reaches Dereth's client, the note they decline doesn't, and one accepted
    /// without the extension comes as a chat line.
    #[test]
    fn an_advocates_waypoint_and_journal_note_are_kept_only_once_confirmed() {
        use dereth_protocol::extensions::{JournalEntry, Waypoint};
        let (mut l, _) = holtburg_with_a_bot();
        let _ = scripted(&mut l.ts.world);
        l.ts.world.ai_players.advocate_greeting_override = Some(false);
        l.ts.world.ai_players.advocates_override = Some(true);
        let adv = advocate_of(&mut l, town_named("Holtburg"));
        with_extensions(&mut l);
        let answer = |name: &str, detail: &str| {
            format!(
                "json:{}",
                serde_json::json!({"say": "Here you are.", "commands": [{"command": name, "target": "me", "detail": detail, "seconds": 0}]})
            )
        };

        let mark = l.mark();
        tell(
            &mut l,
            adv,
            &answer("waypoint", "Holtburg; Holtburg square"),
        );
        assert!(
            l.since::<Waypoint>(mark).is_empty(),
            "not before they say yes"
        );
        let asked = confirm(&mut l, mark, true);
        assert!(asked.contains("Holtburg square"), "{asked}");
        let got = l.since::<Waypoint>(mark).pop().expect("the waypoint");
        assert_eq!(
            (got.from, got.label.as_str()),
            (adv.full(), "Holtburg square")
        );
        assert_eq!(
            got.cell >> 16,
            l.location_of(adv).landblock_id().raw() >> 16,
            "{got:?}"
        );

        let mark = l.mark();
        tell(
            &mut l,
            adv,
            &answer("journal", "Drudges; Hunt them south of town"),
        );
        confirm(&mut l, mark, false);
        assert!(l.since::<JournalEntry>(mark).is_empty(), "declined");

        let session = l.session();
        if let Some(s) = l.ts.world.sessions.get_mut(session) {
            s.extensions.clear();
        }
        l.advance(4.0);
        let mark = l.mark();
        tell(
            &mut l,
            adv,
            &answer("journal", "Drudges again; Hunt them south of town"),
        );
        confirm(&mut l, mark, true);
        assert!(l.since::<JournalEntry>(mark).is_empty(), "no extension");
        assert!(
            told(&l, mark, "Journal note from") && told(&l, mark, "Hunt them south"),
            "as a chat line"
        );
    }

    /// The way from Holtburg to the Obsidian Plains goes round the Cursed Swamp's dungeon, and the
    /// Advocate offers it as notebook pages, one per step, signed, all kept with one yes.
    #[test]
    fn an_advocate_routes_round_dungeons_and_offers_the_way_as_signed_pages() {
        use dereth_protocol::extensions::JournalEntry;
        let (mut l, _) = holtburg_with_a_bot();
        let asked = scripted(&mut l.ts.world);
        l.ts.world.ai_players.advocate_greeting_override = Some(false);
        l.ts.world.ai_players.advocates_override = Some(true);
        let adv = advocate_of(&mut l, town_named("Holtburg"));
        with_extensions(&mut l);

        let q = "what's the quickest way for me to get from here to the Obsidian Plains?";
        tell(&mut l, adv, q);
        let context = context_of(&asked, q);
        let routes = context
            .lines()
            .find(|l| l.starts_with("routes: "))
            .expect("a routes section");
        println!("{routes}");
        assert!(routes.contains("into the Obsidian Plains"), "{routes}");
        assert!(
            !routes.contains("Cursed Swamp"),
            "not through its dungeon: {routes}"
        );
        let (to, pages) =
            l.ts.world
                .ai_players
                .route_pages
                .get(&l.g.full())
                .cloned()
                .expect("the route's pages");
        assert_eq!(to, "the Obsidian Plains");
        let first = pages.first().expect("a first route");

        let mark = l.mark();
        let answer = serde_json::json!({"say": "Here it is.", "commands": [{"command": "route_notes", "target": "me", "detail": "1", "seconds": 0}]});
        tell(&mut l, adv, &format!("json:{answer}"));
        assert!(
            l.since::<JournalEntry>(mark).is_empty(),
            "not before they say yes"
        );
        let offer = confirm(&mut l, mark, true);
        assert!(offer.contains("notebook pages"), "{offer}");
        let got = l.since::<JournalEntry>(mark);
        assert_eq!(got.len(), first.len(), "a page per step");
        for (i, e) in got.iter().enumerate() {
            println!("{}\n{}\n", e.title, e.text);
            assert_eq!(
                e.title,
                format!("To the Obsidian Plains ({}/{})", i + 1, got.len())
            );
            assert!(e.text.contains("Signed, Advocate "), "{}", e.text);
            assert!(e.text.contains(" of Holtburg."), "{}", e.text);
        }
        assert!(
            got[0].text.contains("You are at Holtburg"),
            "{}",
            got[0].text
        );
        let (ns, ew) = got[0].location.expect("the first portal's place");
        assert!(
            (ns - 42.3).abs() < 0.2 && (ew - 33.3).abs() < 0.2,
            "{ns} {ew}"
        );
        assert!(
            got.iter().any(|e| e.location.is_none()),
            "a step in the Town Network has none"
        );
        assert!(
            got.last()
                .is_some_and(|e| e.text.contains("You are there.")),
            "the last page arrives"
        );
    }

    /// The level of the real player in `l`.
    fn level_now(l: &Loop) -> Option<i32> {
        l.ts.world.objects.get(l.g).and_then(|o| o.level())
    }

    /// Advocate `adv` runs `raise_level` for the real player, asked for `detail`.
    fn ask_raise(l: &mut Loop, adv: ObjectGuid, detail: &str) {
        let cmd = ai_players::commands::Command {
            name: "raise_level".to_owned(),
            target: "me".to_owned(),
            detail: detail.to_owned(),
            seconds: 0,
        };
        let g = l.g;
        ai_players::commands::run(
            &mut l.ts.world,
            adv.full(),
            g,
            &cmd,
            &ai_players::situation::Handles::default(),
            0.0,
        );
        l.advance(1.0);
    }

    /// With `advocate_max_grant_level` set, an Advocate's `raise_level` raises the player to the
    /// level asked through the experience grant, held to the setting and never lowering; with it
    /// off, nothing happens.
    #[test]
    fn an_advocate_raises_a_player_to_the_level_asked_up_to_the_server_s_most() {
        let (mut l, _) = holtburg_with_a_bot();
        l.ts.world.ai_players.advocate_greeting_override = Some(false);
        l.ts.world.ai_players.advocates_override = Some(true);
        scripted(&mut l.ts.world);
        let adv = advocate_of(&mut l, town_named("Holtburg"));
        let start = level_now(&l).expect("a level");
        assert!(start < 10, "{start}");

        l.ts.world.ai_players.max_grant_level_override = Some(0);
        ask_raise(&mut l, adv, "30");
        assert_eq!(level_now(&l), Some(start), "off: nothing");

        l.ts.world.ai_players.max_grant_level_override = Some(20);
        let briefing = ai_players::knowledge::world(&mut l.ts.world);
        assert!(briefing.contains("up to level 20"), "{briefing}");
        let credits = |l: &Loop| {
            l.ts.world
                .objects
                .get(l.g)
                .and_then(|o| o.available_skill_credits())
                .unwrap_or(0)
        };
        let before = credits(&l);
        let mark = l.mark();
        ask_raise(&mut l, adv, "level 12");
        assert_eq!(level_now(&l), Some(12));
        assert!(told(&l, mark, "You are now level 12"), "the usual level-up");
        assert!(credits(&l) > before, "skill credits with it");

        ask_raise(&mut l, adv, "5");
        assert_eq!(level_now(&l), Some(12), "never lowered");
        ask_raise(&mut l, adv, "50");
        assert_eq!(level_now(&l), Some(20), "held to the most");
    }

    /// In a Launch world the era's cap (126) holds over a higher setting, in the grant and in
    /// what the Advocate is told.
    #[test]
    fn an_advocate_raises_no_higher_than_the_era_s_cap() {
        let (mut l, _) = holtburg_with_a_bot();
        l.ts.world.ai_players.advocate_greeting_override = Some(false);
        l.ts.world.ai_players.advocates_override = Some(true);
        scripted(&mut l.ts.world);
        l.ts.world.ai_players.max_grant_level_override = Some(275);
        let adv = advocate_of(&mut l, town_named("Holtburg"));
        // After the Advocate stands: the 1999 rules refuse End of Retail creation's skills.
        l.ts.world.era = &empyrean_common::era::LAUNCH;
        assert_eq!(ai_players::max_grant_level(&l.ts.world), 126);
        let briefing = ai_players::knowledge::world(&mut l.ts.world);
        assert!(briefing.contains("up to level 126"), "{briefing}");

        let mark = l.mark();
        ask_raise(&mut l, adv, "275");
        assert_eq!(level_now(&l), Some(126));
        assert!(told(&l, mark, "maximum level of 126"), "the cap's level-up");
        ask_raise(&mut l, adv, "200");
        assert_eq!(level_now(&l), Some(126), "nothing past it");
    }

    /// Advocate `adv` runs `buff` for the real player, asked for `detail`.
    fn ask_buff(l: &mut Loop, adv: ObjectGuid, detail: &str) {
        let cmd = ai_players::commands::Command {
            name: "buff".to_owned(),
            target: "me".to_owned(),
            detail: detail.to_owned(),
            seconds: 0,
        };
        let g = l.g;
        ai_players::commands::run(
            &mut l.ts.world,
            adv.full(),
            g,
            &cmd,
            &ai_players::situation::Handles::default(),
            0.0,
        );
        l.advance(1.0);
    }

    /// The spells on the real player that Advocate `adv` put there.
    fn buffs_from(l: &Loop, adv: ObjectGuid) -> Vec<u32> {
        buffs_on(l, l.g, adv)
    }

    /// The spells on `who` that Advocate `adv` put there.
    fn buffs_on(l: &Loop, who: ObjectGuid, adv: ObjectGuid) -> Vec<u32> {
        l.ts.world
            .objects
            .get(who)
            .and_then(|o| o.biota.properties_enchantment_registry.as_ref())
            .map(|r| {
                r.iter()
                    .filter(|e| e.caster_object_id == adv.full())
                    .filter_map(|e| u32::try_from(e.spell_id).ok())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The `can` line Advocate `adv` is given for the real player.
    fn can_line(l: &mut Loop, adv: ObjectGuid) -> String {
        let g = l.g;
        let mut handles = ai_players::situation::Handles::default();
        ai_players::situation::sections(&mut l.ts.world, adv, g, &mut handles, "buff me")
            .into_iter()
            .find(|(k, _)| *k == "can")
            .map(|(_, v)| v)
            .unwrap_or_default()
    }

    /// The real player in `l` wields a new `name` (the weenie of that name with the lowest class)
    /// at `mask`.
    fn wield_new(l: &mut Loop, name: &str, mask: empyrean_entity::enums::EquipMask) -> ObjectGuid {
        let w = &mut l.ts.world;
        let class = w
            .content
            .get_all_weenies()
            .into_iter()
            .filter(|g| {
                g.weenie_properties_string.iter().any(|p| {
                    p.r#type == empyrean_entity::enums::PropertyString::Name.0 && p.value == name
                })
            })
            .map(|g| g.class_id)
            .min()
            .expect("a weenie of that name");
        let item = empyrean_world::factories::world_object_factory::create_new_world_object_by_wcid_in_world(w, class)
            .expect("made");
        let g = item.guid;
        w.objects.insert(item).expect("in the store");
        let me = l.g;
        player_inventory::try_create_in_inventory_with_networking(w, me, g).expect("in the pack");
        player_inventory::handle_action_get_and_wield_item(w, me, g.full(), mask);
        l.advance(1.0);
        g
    }

    /// Asked to `buff`, an Advocate puts buffs of its town's spell level straight on a real
    /// player within 10 m, with no cast; one farther off, or with `advocate_max_buff_level` at 0,
    /// gets none. A higher level replaces the lower. Its `can` line says which.
    #[test]
    fn an_advocate_buffs_a_player_close_by_at_once() {
        let (mut l, _) = in_holtburg();
        let me = l.g;
        let id = l.id;
        let holtburg = town_named("Holtburg");
        l.ts.world.ai_players.advocate_greeting_override = Some(false);
        l.ts.world.ai_players.advocates_override = Some(true);
        scripted(&mut l.ts.world);
        let adv = advocate_of(&mut l, holtburg);
        let at = ai_players::walk::global(&l.location_of(adv));
        let level_of = |l: &Loop, s: u32| {
            empyrean_world::entity::spell::Spell::new(&l.ts.world, s, false).level()
        };

        l.ts.world.ai_players.max_buff_level_override = Some(0);
        stand_at(&mut l, me, at, 4.0, id);
        assert!(can_line(&mut l, adv).contains("no buffs"));
        ask_buff(&mut l, adv, "");
        assert!(buffs_from(&l, adv).is_empty(), "off: nothing");
        let briefing = ai_players::knowledge::world(&mut l.ts.world);
        assert!(briefing.contains("don't buff"), "{briefing}");

        l.ts.world.ai_players.max_buff_level_override = Some(5);
        stand_at(&mut l, me, at, 25.0, id);
        assert!(can_line(&mut l, adv).contains("too far"));
        ask_buff(&mut l, adv, "");
        assert!(buffs_from(&l, adv).is_empty(), "too far: nothing");

        stand_at(&mut l, me, at, 4.0, id);
        let sword = wield_new(
            &mut l,
            "Long Sword",
            empyrean_entity::enums::EquipMask::MeleeWeapon,
        );
        let shield = wield_new(
            &mut l,
            "Kite Shield",
            empyrean_entity::enums::EquipMask::Shield,
        );
        let line = can_line(&mut l, adv);
        assert!(
            line.contains("level 5 buffs") && line.contains("close enough"),
            "{line}"
        );
        ask_buff(&mut l, adv, "strength");
        let got = buffs_from(&l, adv);
        assert_eq!(got.len(), 1, "only the one asked: {got:?}");
        ask_buff(&mut l, adv, "");
        let got = buffs_from(&l, adv);
        assert!(got.len() > 5, "{got:?}");
        assert!(got.iter().all(|s| level_of(&l, *s) == 5), "{got:?}");
        let name = |l: &Loop, s: u32| {
            empyrean_world::entity::spell::Spell::new(&l.ts.world, s, false)
                .name()
                .to_string()
        };
        let names: Vec<String> = got.iter().map(|s| name(&l, *s)).collect();
        assert!(
            names.iter().any(|n| n == "Heavy Weapon Mastery Other V"),
            "trained: {names:?}"
        );
        assert!(
            !names.iter().any(|n| n.starts_with("War Magic")),
            "untrained: {names:?}"
        );
        let on = |l: &Loop, item: ObjectGuid| -> Vec<String> {
            l.ts.world
                .objects
                .get(item)
                .and_then(|o| o.biota.properties_enchantment_registry.as_ref())
                .map(|r| {
                    r.iter()
                        .filter(|e| e.caster_object_id == adv.full())
                        .map(|e| name(l, u32::try_from(e.spell_id).unwrap_or(0)))
                        .collect()
                })
                .unwrap_or_default()
        };
        // At the end of retail a weapon's buff is an aura on the one wielding it.
        assert!(
            names.iter().any(|n| n == "Aura of Blood Drinker Other V"),
            "the sword's: {names:?}"
        );
        assert!(on(&l, sword).is_empty(), "nothing on the sword itself");
        let guard = on(&l, shield);
        assert!(
            guard.iter().any(|n| n == "Impenetrability V"),
            "the shield: {guard:?}"
        );
        assert!(
            !guard.iter().any(|n| n.contains("Blood")),
            "the shield: {guard:?}"
        );
        assert!(
            !ai_players::buff::advocate_offer(&mut l.ts.world, adv.full(), me, "")
                .iter()
                .any(|(s, _)| got.contains(s)),
            "nothing given is offered again"
        );

        l.ts.world.ai_players.max_buff_level_override = Some(7);
        let level = ai_players::buff::advocate_level(&mut l.ts.world, adv.full());
        assert!((5..=6).contains(&level), "Holtburg: {level}");
        if level > 5 {
            ask_buff(&mut l, adv, "");
            let got = buffs_from(&l, adv);
            assert!(got.iter().any(|s| level_of(&l, *s) == level), "{got:?}");
        }
    }

    /// Asked to buff the fellowship (`target` "party"), an Advocate buffs at once the real player
    /// and each AI Player fellow standing within 20 m, the same spells on each; a fellow farther
    /// off gets none and is named in what it says after. Its `can` line names both.
    #[test]
    fn an_advocate_buffs_a_whole_fellowship_standing_round_it() {
        let (mut l, _) = holtburg_with_a_bot();
        let me = l.g;
        let id = l.id;
        let holtburg = town_named("Holtburg");
        let have = u32::try_from(l.ts.world.ai_players.bots.len()).expect("few");
        l.ts.world.ai_players.max_total_override = Some(have + 2);
        for _ in 0..2 {
            ai_players::log_in_at(&mut l.ts.world, holtburg).expect("a login");
        }
        assert!(l.ts.run_until(90.0, |ts| in_the_world_count(ts) >= 3));
        l.advance(2.0);
        let bots: Vec<ObjectGuid> = in_the_world(&l).into_iter().take(3).collect();
        assert_eq!(bots.len(), 3, "{:?}", ai_players::describe(&l.ts.world));
        l.ts.world.ai_players.advocate_greeting_override = Some(false);
        l.ts.world.ai_players.advocates_override = Some(true);
        l.ts.world.ai_players.max_buff_level_override = Some(5);
        scripted(&mut l.ts.world);
        let adv = advocate_of(&mut l, holtburg);

        let w = &mut l.ts.world;
        w.ai_players.max_companions_override = Some(3);
        // As high as they are, so they join as fellows, not escorts.
        let top = bots
            .iter()
            .filter_map(|b| w.objects.get(*b).and_then(|o| o.level()))
            .max()
            .unwrap_or(1);
        if let Some(o) = w.objects.get_mut(me) {
            o.set_property(empyrean_entity::enums::PropertyInt::Level, top);
        }
        player_fellowship::fellowship_create(w, me, "Testers", true);
        for b in &bots {
            player_fellowship::fellowship_recruit(w, me, Some(*b));
        }
        l.advance(1.0);
        let fs = player_fellowship::fellowship(&l.ts.world, me).expect("mine");
        for b in &bots {
            assert_eq!(
                player_fellowship::fellowship(&l.ts.world, *b),
                Some(fs),
                "{b:?} joined"
            );
            // They stay where they are put.
            if let Some(x) = l.ts.world.ai_players.bots.get_mut(&b.full()) {
                x.hold_until = f64::INFINITY;
            }
        }

        let at = ai_players::walk::global(&l.location_of(adv));
        stand_at(&mut l, me, at, 4.0, id);
        let (near, far) = ([bots[0], bots[1]], bots[2]);
        for (b, dx, dy) in [(near[0], -6.0, 0.0), (near[1], 0.0, 12.0), (far, 60.0, 0.0)] {
            let here = ai_players::walk::ground_at(&l.ts.world, at[0] + dx, at[1] + dy, 0.0);
            player_location::teleport(&mut l.ts.world, b, &here, false);
        }
        assert!(
            l.ts.run_until(20.0, |ts| bots.iter().all(|b| ts
                .world
                .objects
                .get(*b)
                .is_some_and(|o| !o.wo.world_object.teleporting))),
            "out of portal space"
        );
        l.advance(2.0);
        let from_adv = |l: &Loop, b: ObjectGuid| {
            ai_players::body_distance(&l.ts.world, adv, b).expect("both stand")
        };
        for b in near {
            let d = from_adv(&l, b);
            assert!(d < ai_players::buff::ADVOCATE_REACH, "{d}");
        }
        assert!(from_adv(&l, far) > 40.0);
        let name = |l: &Loop, b: ObjectGuid| {
            let n = player::player_name(&l.ts.world, b).expect("named");
            n.trim_start_matches('~').to_owned()
        };
        let line = can_line(&mut l, adv);
        assert!(
            line.contains("also covers their fellows")
                && near.iter().all(|b| line.contains(&name(&l, *b)))
                && line.contains(&format!("too far to buff: {}", name(&l, far))),
            "{line}"
        );
        for g in [me, near[0], near[1], far] {
            assert!(buffs_on(&l, g, adv).is_empty(), "none yet");
        }

        let cmd = ai_players::commands::Command {
            name: "buff".to_owned(),
            target: "party".to_owned(),
            detail: String::new(),
            seconds: 0,
        };
        let said = ai_players::commands::run(
            &mut l.ts.world,
            adv.full(),
            me,
            &cmd,
            &ai_players::situation::Handles::default(),
            0.0,
        );
        l.advance(1.0);
        let mine = buffs_from(&l, adv);
        assert!(mine.len() > 5, "{mine:?}");
        for b in near {
            let theirs = buffs_on(&l, b, adv);
            assert!(theirs.len() > 5, "{b:?}: {theirs:?}");
            // The buffs every body wants, on each of them alike.
            let shared = theirs.iter().filter(|s| mine.contains(s)).count();
            assert!(shared > 5, "{shared} of {theirs:?} as {mine:?}");
        }
        assert!(buffs_on(&l, far, adv).is_empty(), "too far: none");
        let said = said.unwrap_or_default();
        assert!(
            said.contains(&name(&l, far)) && said.contains("too far away"),
            "{said}"
        );

        // Asked again with everyone buffed, it says so rather than nothing.
        let said = ai_players::commands::run(
            &mut l.ts.world,
            adv.full(),
            me,
            &cmd,
            &ai_players::situation::Handles::default(),
            0.0,
        )
        .unwrap_or_default();
        assert!(said.contains("too far away for buffs"), "{said}");
    }

    /// On the February 2005 files an Advocate's buffs are that table's own spells: the ordinary
    /// level 5 and 6 buffs of the era's skills (Sword Mastery, not Heavy Weapons), with the weapon
    /// and shield spells, and the level 7 line under its own names.
    #[test]
    fn the_2005_advocate_buffs_are_the_era_s_own_spells() {
        let content = infiltration_pack();
        let l = create_character_with(pre_tod_dats(), content, &[13, 6, 21, 22, 24]);
        let mut w = l.ts.world;
        let name = |w: &empyrean_world::World, s: u32| {
            empyrean_world::entity::spell::Spell::new(w, s, false)
                .name()
                .to_string()
        };
        for level in [5, 6] {
            let all = ai_players::buff::advocate_buffs(&mut w, level);
            let names: Vec<String> = all.iter().map(|s| name(&w, *s)).collect();
            assert!(names.len() > 30, "{level}: {names:?}");
            assert!(
                names.iter().any(|n| n.starts_with("Sword Mastery Other")),
                "{names:?}"
            );
            assert!(
                !names.iter().any(|n| n.contains("Heavy Weapon")),
                "{names:?}"
            );
        }
        let five: Vec<String> = ai_players::buff::advocate_buffs(&mut w, 5)
            .iter()
            .map(|s| name(&w, *s))
            .collect();
        for weapon_or_shield in ["Blood Drinker V", "Impenetrability V"] {
            assert!(five.iter().any(|n| n == weapon_or_shield), "{five:?}");
        }
        let seven: Vec<String> = ai_players::buff::advocate_buffs(&mut w, 7)
            .iter()
            .map(|s| name(&w, *s))
            .collect();
        for named in [
            "Might of the 5 Mules",
            "Infected Caress",
            "Brogard's Defiance",
        ] {
            assert!(seven.iter().any(|n| n == named), "{seven:?}");
        }
    }

    /// An AI Player killed by something already gone from the world (a bolt, a monster that died
    /// with it) notes its death without a killer rather than panicking.
    #[test]
    fn an_ai_player_killed_by_one_gone_notes_its_death() {
        let (mut l, bot) = holtburg_with_a_bot();
        let gone = ObjectGuid::new(0x8000_FFF0);
        assert!(l.ts.world.objects.get(gone).is_none());
        ai_players::journal::died(&mut l.ts.world, bot, Some(gone));
        let journal = journal_of(&l, bot);
        assert!(
            journal
                .iter()
                .any(|e| e.contains("died ") && !e.contains("died to")),
            "{journal:?}"
        );
    }

    /// An AI Player whose death was cut short (dead, never sent to its lifestone) is sent there
    /// after a while, and one lying dead when it logs out still leaves.
    #[test]
    fn an_ai_player_left_dead_is_revived_and_can_log_out() {
        let (mut l, bot) = holtburg_with_a_bot();
        let id = bot.full();
        // Bound in Holtburg (unbound, it would wake where it entered the world, the Academy, and
        // log out there, a dungeon with no one to follow).
        let home = l.location_of(bot);
        if let Some(o) = l.ts.world.objects.get_mut(bot) {
            o.set_sanctuary(Some(home));
        }
        let kill = |w: &mut empyrean_world::World| {
            let health = w.objects.get(bot).expect("the bot").health();
            empyrean_world::dispatch::update_vital::update_vital(w, bot, health, 0);
            w.objects
                .get_mut(bot)
                .expect("the bot")
                .wo
                .world_object
                .is_busy = true;
        };
        let alive = |l: &Loop| {
            l.ts.world
                .objects
                .get(bot)
                .is_some_and(|o| o.health().current(o) > 0)
        };
        kill(&mut l.ts.world);
        l.advance(10.0);
        assert!(!alive(&l), "not before the limit");
        assert!(
            l.ts.run_until(40.0, |ts| ts
                .world
                .objects
                .get(bot)
                .is_some_and(|o| o.health().current(o) > 0)),
            "revived"
        );

        kill(&mut l.ts.world);
        ai_players::log_out(&mut l.ts.world, id);
        assert!(
            l.ts.run_until(60.0, |ts| !ts.world.ai_players.bots.contains_key(&id)),
            "it leaves"
        );
    }

    /// At a shutdown every AI Player is saved and gone at once, one lying dead too, while the
    /// real player is left to log out as a player does.
    #[test]
    fn a_shutdown_saves_and_takes_out_ai_players_at_once() {
        let (mut l, bot) = holtburg_with_a_bot();
        let w = &mut l.ts.world;
        let health = w.objects.get(bot).expect("the bot").health();
        empyrean_world::dispatch::update_vital::update_vital(w, bot, health, 0);
        let me = l.g;
        let w = &mut l.ts.world;
        ai_players::shut_down(w);
        assert!(w.ai_players.bots.is_empty());
        assert!(w.objects.get(bot).is_none(), "out of the world");
        assert!(
            w.player_manager.offline_players.get(&bot.full()).is_some(),
            "saved, offline"
        );
        assert!(w.objects.get(me).is_some(), "the real player stays");
    }

    /// A fellow in heal mode heals its player when they are badly hurt.
    #[test]
    fn a_healing_fellow_heals_its_hurt_player() {
        let (mut l, _) = holtburg_with_a_bot();
        let me = l.g;
        let _ = scripted(&mut l.ts.world);
        let holtburg = ai_players::towns::TOWNS
            .iter()
            .position(|t| t.name == "Holtburg")
            .expect("Holtburg");
        l.ts.world.ai_players.max_total_override = Some(40);
        // An AI Player that can heal others.
        let mut healer = None;
        for _ in 0..25 {
            healer = in_the_world(&l).into_iter().find(|b| {
                creature_equipment::get_equipped_wand(&l.ts.world, *b).is_some()
                    && ai_players::commands::boost_spell(&l.ts.world, *b, "health").is_some()
            });
            if healer.is_some() {
                break;
            }
            ai_players::log_in_at(&mut l.ts.world, holtburg).expect("a login");
            l.advance(3.0);
        }
        let bot = healer.expect("an AI Player that heals");
        let name = player::player_name(&l.ts.world, bot).expect("a name");
        let bare = name.trim_start_matches(ai_players::MARKER).to_owned();
        for line in ["come here", "follow me"] {
            l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
                message: line.into(),
                target_name: bare.clone(),
            });
            answered(&mut l);
        }
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: "heal".into(),
            target_name: bare,
        });
        l.advance(1.0);
        // Badly hurt.
        let w = &mut l.ts.world;
        let health = w.objects.get(me).expect("me").health();
        let most = health.max_value(
            &mut empyrean_world::world_objects::entity::creature_attribute::StatCtx::in_world(
                w, me,
            ),
        );
        let down = i32::try_from(most).unwrap_or(30) * 3 / 4;
        empyrean_world::world_objects::creature_vitals::update_vital_delta(w, me, health, -down);
        let hurt = l.health(me).unwrap_or(0);
        let mut healed = false;
        for _ in 0..60 {
            l.advance(1.0);
            if l.health(me).unwrap_or(0) > hurt + 2 {
                healed = true;
                break;
            }
        }
        assert!(
            healed,
            "healed from {hurt}: {:?}",
            ai_players::describe(&l.ts.world)
        );
    }

    /// A war mage AI Player in a fellowship, in the Academy, never casts at a monster with a wall
    /// between them: it goes round until it has a clear line, then casts.
    #[test]
    fn a_war_mage_ai_player_casts_only_with_a_clear_line() {
        use ai_players::fellows::Stance;
        use empyrean_world::world_objects::world_object::is_direct_visible;
        let (mut l, _, academy) = holtburg_with_a_bot_from_the_academy();
        let me = l.g;
        let _ = scripted(&mut l.ts.world);
        let holtburg = town_named("Holtburg");
        l.ts.world.ai_players.max_total_override = Some(40);
        let war = ai_players::hunt::Style::Magic(MagicSchool::WarMagic);
        let mut mage = None;
        for _ in 0..30 {
            for b in in_the_world(&l) {
                if ai_players::hunt::style(&mut l.ts.world, b) == war {
                    mage = Some(b);
                }
            }
            if mage.is_some() {
                break;
            }
            ai_players::log_in_at(&mut l.ts.world, holtburg).expect("a login");
            l.advance(3.0);
        }
        let bot = mage.expect("a war mage AI Player");
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        let level = w.objects.get(bot).and_then(|o| o.level()).unwrap_or(1);
        if let Some(o) = w.objects.get_mut(me) {
            o.set_property(empyrean_entity::enums::PropertyInt::Level, level);
        }
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        l.advance(0.5);
        let stance = |l: &mut Loop, s: Stance| {
            if let Some(f) =
                l.ts.world
                    .ai_players
                    .bots
                    .get_mut(&bot.full())
                    .and_then(|b| b.fellow.as_mut())
            {
                f.stance = s;
            }
        };
        stance(&mut l, Stance::Passive);
        player_location::teleport(&mut l.ts.world, me, &academy, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(2.0);

        // Creatures' spots in the Academy 8 to 25 m apart in different rooms, in range of a bolt.
        let places: Vec<Position> = l
            .nearby(|o| o.biota.weenie_type == empyrean_entity::enums::WeenieType::Creature)
            .into_iter()
            .filter(|g| *g != me && *g != bot)
            .filter_map(|g| l.ts.world.objects.get(g).and_then(|o| o.location()))
            .filter(Position::indoors)
            .collect();
        let apart = |a: &Position, b: &Position| {
            let (a, b) = (ai_players::walk::global(a), ai_players::walk::global(b));
            dereth_primitives::num::math::hypotf(a[0] - b[0], a[1] - b[1])
        };
        let mut pairs = Vec::new();
        for (i, a) in places.iter().enumerate() {
            for b in places.iter().skip(i + 1) {
                let d = apart(a, b);
                if a.cell() != b.cell() && d > 8.0 && d < 25.0 {
                    pairs.push((*a, *b));
                }
            }
        }
        assert!(!pairs.is_empty(), "two rooms apart");

        // The player and a drudge at one, the AI Player at the other with a wall between: the
        // first pair it finds a line from will do.
        let fight = |l: &Loop| {
            l.ts.world
                .ai_players
                .bots
                .get(&bot.full())
                .and_then(|b| b.fellow.as_ref())
                .map(|f| (f.fight.target, f.fight.attacks, f.fight.held))
                .unwrap_or_default()
        };
        let hold = |l: &mut Loop, until: f64| {
            if let Some(b) = l.ts.world.ai_players.bots.get_mut(&bot.full()) {
                b.hold_until = until;
            }
        };
        let mut tried = 0;
        let mut through_walls = Vec::new();
        let mut clear_cast = None;
        for (mine, far) in &pairs {
            if tried == 6 {
                break;
            }
            hold(&mut l, f64::MAX);
            player_location::teleport(&mut l.ts.world, me, mine, false);
            l.advance(0.5);
            l.action(&CharacterLoginCompleteNotification);
            player_location::teleport(&mut l.ts.world, bot, far, false);
            l.advance(2.0);
            if is_direct_visible(&mut l.ts.world, bot, me) {
                continue;
            }
            let before = l.nearby_wcid(DRUDGE_SKULKER);
            l.admin_command("@create drudgeskulker");
            l.advance(0.5);
            let Some(drudge) = l
                .nearby_wcid(DRUDGE_SKULKER)
                .into_iter()
                .find(|g| !before.contains(g))
            else {
                continue;
            };
            if is_direct_visible(&mut l.ts.world, bot, drudge) {
                empyrean_world::world_objects::world_object::destroy(
                    &mut l.ts.world,
                    drudge,
                    true,
                    false,
                );
                continue;
            }
            tried += 1;
            stance(&mut l, Stance::Defensive);
            hold(&mut l, 0.0);
            let mut blocked_on_it = false;
            let (_, mut attacks, _) = fight(&l);
            for _ in 0..450 {
                ai_players::planner::Planner::wait(&mut l.ts.world, Duration::from_millis(50));
                l.advance(0.1);
                let w = &mut l.ts.world;
                let health = w.objects.get(me).expect("me").health();
                empyrean_world::world_objects::creature_vitals::update_vital_delta(
                    w, me, health, 1000,
                );
                let (target, now, held) = fight(&l);
                let Some(t) = target else { continue };
                let clear = is_direct_visible(&mut l.ts.world, bot, t);
                if t == drudge && !clear {
                    blocked_on_it = true;
                }
                if now > attacks {
                    attacks = now;
                    if clear && t == drudge {
                        clear_cast = Some((held, apart(&l.location_of(bot), &l.location_of(t))));
                        break;
                    }
                    through_walls.push(l.location_of(bot));
                }
            }
            println!(
                "pair {}: blocked on the drudge {drudge:?} {blocked_on_it}, {:?}, {:?}",
                apart(mine, far),
                fight(&l),
                ai_players::describe(&l.ts.world)
            );
            stance(&mut l, Stance::Passive);
            empyrean_world::world_objects::world_object::destroy(
                &mut l.ts.world,
                drudge,
                true,
                false,
            );
            l.advance(1.0);
            assert!(
                through_walls.is_empty(),
                "{} casts through a wall, the first from {:?}",
                through_walls.len(),
                through_walls.first()
            );
            if blocked_on_it && clear_cast.is_some() {
                break;
            }
            clear_cast = None;
        }
        let (held, d) = clear_cast.unwrap_or_else(|| {
            panic!(
                "the AI Player found a clear line and cast: {:?}",
                ai_players::describe(&l.ts.world)
            )
        });
        println!("Cast with a clear line from {d} m, after holding {held} casts");
    }

    /// Holtburg's town AI Players in the world: not hunters, fellows or Advocates.
    fn town_folk(w: &empyrean_world::World) -> Vec<u32> {
        w.ai_players
            .bots
            .iter()
            .filter(|(_, b)| {
                b.stage == Stage::InWorld
                    && b.placed
                    && !b.advocate
                    && b.hunt.is_none()
                    && b.fellow.is_none()
            })
            .map(|(id, _)| *id)
            .collect()
    }

    /// A second of the world, the route planner caught up first.
    fn a_second(l: &mut Loop) {
        ai_players::planner::Planner::wait(&mut l.ts.world, Duration::from_secs(60));
        l.advance(1.0);
    }

    /// Holtburg with its AI Players and no more logins; the first of them made a Holtburg town AI
    /// Player.
    fn holtburg_town_folk() -> (Loop, u32) {
        let (mut l, bot) = holtburg_with_a_bot();
        let holtburg = town_named("Holtburg");
        let w = &mut l.ts.world;
        let have = w.ai_players.bots.values().filter(|b| !b.advocate).count();
        w.ai_players.max_total_override = Some(u32::try_from(have).expect("few"));
        let id = bot.full();
        if let Some(b) = w.ai_players.bots.get_mut(&id) {
            b.hunt = None;
            b.walk = None;
            b.town = holtburg;
        }
        (l, id)
    }

    fn metres_xy(a: [f32; 3], b: [f32; 2]) -> f32 {
        dereth_primitives::num::math::hypotf(a[0] - b[0], a[1] - b[1])
    }

    /// Town AI Players walk about Holtburg, never run, and stop at their errands clear of the
    /// buildings' walls.
    #[test]
    fn town_ai_players_walk_in_town_and_stop_clear_of_walls() {
        let (mut l, _) = holtburg_town_folk();
        // A few more about town.
        let holtburg = town_named("Holtburg");
        let w = &mut l.ts.world;
        let more = w.ai_players.max_total_override.unwrap_or(0) + 4;
        w.ai_players.max_total_override = Some(more);
        for _ in 0..4 {
            ai_players::log_in_at(w, holtburg).expect("a town AI Player");
        }
        let mut trail: std::collections::HashMap<u32, Vec<[f32; 3]>> =
            std::collections::HashMap::new();
        let mut fastest = 0.0f32;
        let mut walked = false;
        let mut spots: Vec<Position> = Vec::new();
        for _ in 0..300 {
            a_second(&mut l);
            let w = &l.ts.world;
            for id in town_folk(w) {
                let Some(at) = w
                    .objects
                    .get(ObjectGuid::new(id))
                    .and_then(WorldObject::location)
                else {
                    continue;
                };
                let g = ai_players::walk::global(&at);
                // Over four seconds, as steps fall unevenly in one; a jump is a portal home.
                let t = trail.entry(id).or_default();
                t.push(g);
                if t.len() >= 5 {
                    let w5 = &t[t.len() - 5..];
                    let jumped = w5
                        .windows(2)
                        .any(|p| metres_xy(p[0], [p[1][0], p[1][1]]) > 15.0);
                    if !jumped {
                        let v = metres_xy(w5[0], [w5[4][0], w5[4][1]]) / 4.0;
                        fastest = fastest.max(v);
                    }
                }
                walked |= ai_players::walk::walking(w, id);
                let b = &w.ai_players.bots[&id];
                let there = b.day.as_ref().is_some_and(|d| d.there) && b.walk.is_none();
                let new = spots
                    .iter()
                    .all(|s| metres_xy(ai_players::walk::global(s), [g[0], g[1]]) > 0.5);
                if there && !at.indoors() && new {
                    spots.push(at);
                }
            }
        }
        println!(
            "Fastest {fastest} m/s over four seconds; {} spots stood at",
            spots.len()
        );
        assert!(walked, "a town AI Player walked");
        assert!(fastest > 1.0, "someone moved: {fastest} m/s");
        assert!(
            fastest <= 3.5,
            "a town AI Player walks ({} m/s), never runs: {fastest} m/s",
            ai_players::walk::WALK_SPEED
        );
        assert!(spots.len() >= 4, "AI Players stood at their errands");
        let clear = ai_players::planner::clear_of_walls(&l.ts.world, &spots, 0.4);
        let close: Vec<String> = spots
            .iter()
            .zip(&clear)
            .filter(|(_, c)| !**c)
            .map(|(s, _)| format!("{:?}", ai_players::map_coords(s)))
            .collect();
        assert!(
            close.is_empty(),
            "{} of {} spots hug a wall: {close:?}",
            close.len(),
            spots.len()
        );
    }

    /// A town AI Player sent shopping walks to the shop's door, opens it, walks in to the
    /// shopkeeper, stays a while and comes back out.
    #[test]
    fn a_town_ai_player_shops_inside_through_the_door_and_comes_back_out() {
        let (mut l, id) = holtburg_town_folk();
        let g = ObjectGuid::new(id);
        let holtburg = town_named("Holtburg");
        let places = ai_players::places::of_town(&mut l.ts.world, holtburg);
        // The shop with an unlocked door nearest its keeper.
        let w = &l.ts.world;
        let door_of = |p: &ai_players::places::Place| {
            let lb = empyrean_entity::LandblockId::new(p.cell | 0xFFFF);
            w.landblock_manager
                .landblocks
                .get(lb)
                .map(|b| b.get_all_world_objects_for_diagnostics())
                .unwrap_or_default()
                .into_iter()
                .filter(|d| {
                    w.objects.get(*d).is_some_and(|o| {
                        o.biota.weenie_type == empyrean_entity::enums::WeenieType::Door
                            && !o.is_locked()
                    })
                })
                .filter_map(|d| {
                    let at = w.objects.get(d).and_then(WorldObject::location)?;
                    Some((metres_xy(ai_players::walk::global(&at), p.at), d))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
        };
        let (_, shop, door) = places
            .iter()
            .filter(|p| p.kind == ai_players::places::Kind::Shop && p.indoors)
            .filter_map(|p| door_of(p).map(|(d, door)| (d, *p, door)))
            .filter(|(d, _, _)| *d < 15.0)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .expect("a Holtburg shop with a door");
        // Its doors: a building may have more than one, and it uses the one its way goes through.
        let doors: Vec<(ObjectGuid, [f32; 3])> = l
            .nearby(|o| o.biota.weenie_type == empyrean_entity::enums::WeenieType::Door)
            .into_iter()
            .map(|d| (d, ai_players::walk::global(&l.location_of(d))))
            .filter(|(_, at)| metres_xy(*at, shop.at) < 15.0)
            .collect();
        assert!(doors.iter().any(|(d, _)| *d == door), "its door");
        ai_players::schedule::shop_next(&mut l.ts.world, id, shop);
        let mut inside = false;
        let mut opened = false;
        let mut out_again = false;
        let mut shopped_at = None;
        for second in 0..300 {
            a_second(&mut l);
            let w = &l.ts.world;
            let Some(at) = w.objects.get(g).and_then(WorldObject::location) else {
                continue;
            };
            let here = ai_players::walk::global(&at);
            let d = w.ai_players.bots[&id].day.clone().expect("a day");
            if second % 10 == 0 {
                println!(
                    "{second} s: {:?} indoors {} phase {:?}",
                    ai_players::map_coords(&at),
                    at.indoors(),
                    d.phase
                );
            }
            inside |= at.indoors();
            opened |= doors.iter().any(|(d, at)| {
                w.objects.get(*d).is_some_and(WorldObject::is_open)
                    && metres_xy(here, [at[0], at[1]]) < 6.0
            });
            if d.shopped > 0 && shopped_at.is_none() {
                shopped_at = Some(metres_xy(here, shop.at));
            }
            if d.shopped > 0 && !at.indoors() && d.done > 0 {
                out_again = true;
                println!("Doors opened {}, out after {second} s", d.doors_opened);
                break;
            }
        }
        assert!(opened, "a door of the shop was open with it at the door");
        assert!(inside, "it went inside");
        let near = shopped_at.expect("it reached the shopkeeper");
        assert!(near < 4.0, "beside the shopkeeper: {near} m");
        assert!(out_again, "it came back out and went on with its day");
    }

    /// A tell to a town AI Player stops it where it stands and holds its day; after a while it
    /// takes its day up again.
    #[test]
    fn a_tell_pauses_a_town_ai_players_day_and_it_resumes() {
        let (mut l, id) = holtburg_town_folk();
        let g = ObjectGuid::new(id);
        let _ = scripted(&mut l.ts.world);
        for _ in 0..10 {
            a_second(&mut l);
        }
        let name = player::player_name(&l.ts.world, g).expect("a name");
        l.action(&dereth_protocol::comms::CommunicationTalkDirectByName {
            message: r#"json:{"say":"Hello there.","commands":[]}"#.into(),
            target_name: name,
        });
        answered(&mut l);
        let now = ai_players::now(&l.ts.world);
        assert!(
            ai_players::schedule::paused(&l.ts.world, id, now),
            "paused by the tell"
        );
        let held = l.location_of(g);
        let before = l.ts.world.ai_players.bots[&id].day.clone().expect("a day");
        for _ in 0..15 {
            a_second(&mut l);
            let moved = metres_xy(
                ai_players::walk::global(&l.location_of(g)),
                [
                    ai_players::walk::global(&held)[0],
                    ai_players::walk::global(&held)[1],
                ],
            );
            assert!(moved < 0.5, "it stands while paused: moved {moved} m");
        }
        let after_pause = l.ts.world.ai_players.bots[&id].day.clone().expect("a day");
        assert_eq!(after_pause.done, before.done, "no errand done while paused");
        // Past the pause: on with its day.
        let mut moved = false;
        // The 30 s pause, and time to set off again.
        for _ in 0..120 {
            a_second(&mut l);
            let at = ai_players::walk::global(&l.location_of(g));
            let h = ai_players::walk::global(&held);
            moved |= metres_xy(at, [h[0], h[1]]) > 3.0;
            let d = l.ts.world.ai_players.bots[&id].day.clone().expect("a day");
            if moved && d.resumed > before.resumed {
                break;
            }
        }
        let d = l.ts.world.ai_players.bots[&id].day.clone().expect("a day");
        let now = ai_players::now(&l.ts.world);
        assert!(!ai_players::schedule::paused(&l.ts.world, id, now));
        assert!(d.resumed > before.resumed, "its day was taken up again");
        assert!(moved, "it walked on to its errands");
    }

    /// About every `town_hunt_minutes` a town AI Player that fights walks out to hunt near its
    /// town, and a hunter comes back to town; the Advocate stays at its post.
    #[test]
    fn ai_players_go_out_hunting_and_come_back_to_town_by_turns() {
        let (mut l, _) = holtburg_with_a_bot();
        let holtburg = town_named("Holtburg");
        let me = ai_players::map_coords(&l.location());
        let w = &mut l.ts.world;
        let ground = ai_players::hunt::pick_ground(w, me, 1500.0, &[me], 400.0).expect("a ground");
        let have = w.ai_players.bots.values().filter(|b| !b.advocate).count();
        w.ai_players.max_total_override = Some(u32::try_from(have + 1).expect("few"));
        ai_players::log_in_hunter_at(w, ground).expect("a hunter");
        assert!(
            l.ts.run_until(60.0, |ts| ts.world.ai_players.bots.values().any(|b| b
                .hunt
                .is_some()
                && b.placed
                && b.stage == Stage::InWorld)),
            "the hunter logs in"
        );
        let w = &mut l.ts.world;
        w.ai_players.town_hunt_seconds_override = Some(20.0);
        let fights = |w: &empyrean_world::World, id: u32| {
            w.objects
                .get(ObjectGuid::new(id))
                .is_some_and(|o| ai_players::hunt::fights(&o.biota))
        };
        let ids: Vec<u32> = w.ai_players.bots.keys().copied().collect();
        let mut started = std::collections::HashMap::new();
        for id in ids {
            let fighter = fights(w, id);
            let Some(b) = w.ai_players.bots.get_mut(&id) else {
                continue;
            };
            if b.advocate || !fighter || b.stage != Stage::InWorld {
                continue;
            }
            b.town = holtburg;
            b.shift_at = 0.0;
            started.insert(id, b.hunt.is_some());
        }
        assert!(
            started.values().any(|h| *h) && started.values().any(|h| !*h),
            "a hunter and a town AI Player that fights: {started:?}"
        );
        let advocate =
            l.ts.world
                .ai_players
                .bots
                .iter()
                .find(|(_, b)| b.advocate && b.town == holtburg)
                .map(|(id, _)| *id);
        let mut to_hunt = false;
        let mut to_town = false;
        let mut back_in_town = false;
        for second in 0..300 {
            a_second(&mut l);
            let w = &l.ts.world;
            for (id, hunting) in &started {
                let Some(b) = w.ai_players.bots.get(id) else {
                    continue;
                };
                to_hunt |= !hunting && b.hunt.is_some();
                if *hunting && b.hunt.is_none() {
                    to_town = true;
                    let at = w
                        .objects
                        .get(ObjectGuid::new(*id))
                        .and_then(WorldObject::location);
                    back_in_town |= at.is_some_and(|a| {
                        let m = ai_players::map_coords(&a);
                        dereth_primitives::num::math::hypot(m.0 - HOLTBURG.0, m.1 - HOLTBURG.1)
                            * 240.0
                            < 200.0
                    });
                }
            }
            if let Some(a) = advocate {
                assert!(
                    w.ai_players.bots[&a].hunt.is_none(),
                    "the Advocate keeps its post"
                );
            }
            if second % 20 == 0 {
                println!("{second} s: {:?}", ai_players::describe(w));
            }
            if to_hunt && back_in_town {
                break;
            }
        }
        assert!(to_hunt, "a town AI Player went out hunting");
        assert!(to_town, "a hunter came back to town");
        assert!(back_in_town, "the hunter walked back into Holtburg");
    }

    /// The AI Players for Holtburg, ordinary ones (not hunters or Advocates), and where each
    /// first stood in the world.
    fn holtburg_arrivals(l: &mut Loop, within: f64) -> std::collections::BTreeMap<u32, Position> {
        let holtburg = ai_players::towns::TOWNS
            .iter()
            .position(|t| t.name == "Holtburg")
            .expect("Holtburg");
        let want = ai_players::towns::TOWNS[holtburg].size.capacity();
        let mut first = std::collections::BTreeMap::new();
        l.ts.run_until(within, |ts| {
            let w = &ts.world;
            for (id, b) in &w.ai_players.bots {
                if b.town != holtburg || b.advocate || b.hunt.is_some() {
                    continue;
                }
                if b.stage == Stage::InWorld && !first.contains_key(id) {
                    if let Some(at) = w
                        .objects
                        .get(ObjectGuid::new(*id))
                        .and_then(|o| o.location())
                    {
                        first.insert(*id, at);
                    }
                }
            }
            let town_bots = w
                .ai_players
                .bots
                .values()
                .filter(|b| b.town == holtburg && !b.advocate)
                .count();
            town_bots >= want
                && first.len()
                    == w.ai_players
                        .bots
                        .values()
                        .filter(|b| b.town == holtburg && !b.advocate && b.hunt.is_none())
                        .count()
        });
        first
    }

    /// A real player arriving in Holtburg finds it full of AI Players at once, not one every few
    /// seconds, within the cap; each stands where it was meant to arrive (it logged in there, not
    /// by portal or ACE's relocation), outdoors, apart from the others and spread through town.
    #[test]
    fn a_town_fills_at_once_when_a_real_player_arrives() {
        let (mut l, _) = in_holtburg();
        l.ts.world.ai_players.max_total_override = Some(60);
        let holtburg = ai_players::towns::TOWNS
            .iter()
            .position(|t| t.name == "Holtburg")
            .expect("Holtburg");
        let want = ai_players::towns::TOWNS[holtburg].size.capacity();
        ai_players::set_enabled(&mut l.ts.world, true);
        let first = holtburg_arrivals(&mut l, 4.0);
        let w = &l.ts.world;
        let have = w
            .ai_players
            .bots
            .values()
            .filter(|b| b.town == holtburg && !b.advocate)
            .count();
        assert!(
            have >= want,
            "Holtburg has its {want} within seconds, not {have}: {:?}",
            ai_players::describe(w)
        );
        let active = w
            .ai_players
            .bots
            .values()
            .filter(|b| !b.advocate && b.stage != Stage::LoggingOut)
            .count();
        assert!(active <= ai_players::cap(w), "within the cap");
        assert!(first.len() >= 2, "town AI Players arrived: {first:?}");

        let spots: Vec<[f32; 3]> = first.values().map(ai_players::walk::global).collect();
        for (id, at) in &first {
            let g = ObjectGuid::new(*id);
            assert!(
                !at.indoors(),
                "{g} arrived outdoors: {}",
                at.to_loc_string()
            );
            let journal = journal_of(&l, g);
            assert!(
                journal.iter().any(|e| e.contains("logged in in Holtburg")),
                "{g} logged in where it was meant to: {journal:?}"
            );
            assert!(
                !journal.iter().any(|e| e.contains("arrived by portal")),
                "{g} was not sent on by portal: {journal:?}"
            );
            assert!(l.ts.world.ai_players.bots[id].placed);
        }
        let mut widest = 0.0f32;
        for (i, a) in spots.iter().enumerate() {
            for b in &spots[i + 1..] {
                let d = dereth_primitives::num::math::hypotf(a[0] - b[0], a[1] - b[1]);
                assert!(d >= 2.5, "two AI Players arrived {d:.1} m apart: {spots:?}");
                widest = widest.max(d);
            }
        }
        assert!(widest > 30.0, "spread through town, not clumped: {spots:?}");
        assert!(
            l.ts.world.ai_players.arrivals.is_empty(),
            "every arrival is done"
        );
    }

    /// A character saved where a login cannot place it (against a static in Arwic) arrives at a
    /// spot of its own in its town, Holtburg, all the same, logged in there.
    #[test]
    fn an_ai_player_saved_where_it_cannot_stand_arrives_somewhere_it_can() {
        use empyrean_entity::enums::PositionType;
        let (mut l, bot) = holtburg_with_a_bot();
        let id = bot.full();
        let town = l.ts.world.ai_players.bots[&id].town;
        ai_players::log_out(&mut l.ts.world, id);
        assert!(
            l.ts.run_until(30.0, |ts| !ts.world.ai_players.bots.contains_key(&id)
                && !ts.world.objects.contains(bot)),
            "it logs out"
        );

        // Outdoors in Arwic, against a static: a login there was relocated to ACE's fallback.
        let w = &mut l.ts.world;
        let mut wall = Position::new();
        wall.set_landblock_id(empyrean_entity::LandblockId::new(0xC6A9_001B));
        wall.position_x = 91.746_09;
        wall.position_y = 55.109_375;
        wall.position_z = 42.48;
        assert!(
            ai_players::arrival::placed_at(w, id, &wall).is_none(),
            "a login refuses {}",
            wall.to_loc_string()
        );
        w.player_manager
            .offline_players
            .get_mut(&id)
            .expect("offline")
            .biota
            .set_position(PositionType::Location, &wall);

        ai_players::log_in_character(w, town, id).expect("a login");
        assert!(
            l.ts.run_until(30.0, |ts| ts
                .world
                .ai_players
                .bots
                .get(&id)
                .is_some_and(|b| b.stage == Stage::InWorld)),
            "it logs in: {:?}",
            ai_players::describe(&l.ts.world)
        );
        let at = l.location_of(bot);
        let (wg, ag) = (
            ai_players::walk::global(&wall),
            ai_players::walk::global(&at),
        );
        assert!(
            dereth_primitives::num::math::hypotf(wg[0] - ag[0], wg[1] - ag[1]) > 1.0,
            "not at the refused spot {}",
            wall.to_loc_string()
        );
        assert!(!at.indoors(), "outdoors: {}", at.to_loc_string());
        let (ns, ew) = ai_players::map_coords(&at);
        assert!(
            dereth_primitives::num::math::hypot(ns - HOLTBURG.0, ew - HOLTBURG.1) * 240.0 < 150.0,
            "in Holtburg, not relocated: {}",
            at.to_loc_string()
        );
        assert!(
            journal_of(&l, bot)
                .iter()
                .any(|e| e.contains("logged in in Holtburg")),
            "logged in where it was meant to: {:?}",
            journal_of(&l, bot)
        );
        // Still there a while later: no relocation followed.
        l.advance(7.0);
        let later = l.location_of(bot);
        assert_eq!(
            later.landblock_id().raw() >> 16,
            at.landblock_id().raw() >> 16,
            "no relocation followed"
        );
    }

    /// A hunter arrives on its hunting ground, not in town.
    #[test]
    fn a_hunter_arrives_on_its_ground() {
        let (mut l, _) = in_holtburg();
        ai_players::set_enabled(&mut l.ts.world, true);
        l.ts.world.ai_players.max_total_override = Some(60);
        assert!(
            l.ts.run_until(10.0, |ts| ts
                .world
                .ai_players
                .bots
                .values()
                .any(|b| b.hunt.is_some() && b.stage == Stage::InWorld)),
            "a hunter logs in: {:?}",
            ai_players::describe(&l.ts.world)
        );
        let w = &l.ts.world;
        let (id, ground) = w
            .ai_players
            .bots
            .iter()
            .find_map(|(id, b)| {
                (b.stage == Stage::InWorld)
                    .then_some(())
                    .and(b.hunt.as_ref().map(|h| (*id, h.ground)))
            })
            .expect("a hunter");
        let at = l.location_of(ObjectGuid::new(id));
        let g = ai_players::walk::global(&at);
        let c = ai_players::hunt::centre_of(ground);
        assert!(
            dereth_primitives::num::math::hypotf(g[0] - c[0], g[1] - c[1]) <= 90.0,
            "on its ground: {} for {ground:#06x}",
            at.to_loc_string()
        );
        assert!(!at.indoors());
    }

    /// A drudge beside an AI Player just come into the world neither picks nor keeps it as a
    /// target, nor hurts it, for its first 20 s; afterwards it does.
    #[test]
    fn monsters_leave_an_ai_player_alone_for_its_first_twenty_seconds() {
        use empyrean_world::managers::landblock_manager;
        use empyrean_world::world_objects::monster_awareness;
        const DRUDGE_SKULKER: u32 = 7;

        let (mut l, bot) = holtburg_with_a_bot();
        let id = bot.full();
        let me = l.g;
        let w = &mut l.ts.world;
        let appeared = w.ai_players.bots[&id].appeared;
        let since = |w: &empyrean_world::World| ai_players::now(w) - appeared;
        assert!(since(w) < 10.0, "just arrived: {} s", since(w));
        assert!(ai_players::untouchable(w, id));
        // The real player is out of it, and the AI Player stays put.
        w.objects.get_mut(me).expect("me").set_attackable(false);
        let hold = ai_players::now(w) + 600.0;
        w.ai_players.bots.get_mut(&id).expect("bot").hold_until = hold;

        let mut at = l.location_of(bot);
        at.position_x += 1.5;
        let w = &mut l.ts.world;
        let mut o = empyrean_world::factories::world_object_factory::create_new_world_object_by_wcid_in_world(
            w,
            DRUDGE_SKULKER,
        )
        .expect("a drudge");
        o.set_location(Some(at));
        let drudge = o.guid;
        w.objects.insert(o).expect("new");
        assert!(landblock_manager::add_object(w, drudge, false));
        l.advance(0.5);

        // Already after it when the grace starts, and not due to look for another: dropped.
        let w = &mut l.ts.world;
        monster_combat::set_attack_target(w, drudge, Some(bot));
        monster_awareness::wake_up(w, drudge, false);
        monster_awareness::fields_mut(w, drudge).next_find_target = f64::MAX;
        let health = |w: &empyrean_world::World| {
            let o = w.objects.get(bot).expect("bot");
            o.health().current(o)
        };
        let full = health(w);
        while since(&l.ts.world) < ai_players::ARRIVAL_GRACE - 0.5 {
            l.advance(0.5);
            let w = &mut l.ts.world;
            assert_ne!(monster_combat::attack_target(w, drudge), Some(bot));
            assert!(!monster_awareness::get_attack_targets(w, drudge).contains(&bot));
            assert!(health(w) >= full, "unhurt at {} s", since(w));
        }

        // Its grace over: picked, kept and hit.
        while since(&l.ts.world) < ai_players::ARRIVAL_GRACE + 0.5 {
            l.advance(0.5);
        }
        let w = &mut l.ts.world;
        assert!(!ai_players::untouchable(w, id));
        assert!(monster_awareness::get_attack_targets(w, drudge).contains(&bot));
        monster_combat::set_attack_target(w, drudge, Some(bot));
        monster_awareness::wake_up(w, drudge, false);
        let before = health(w);
        assert!(
            l.ts.run_until(60.0, |ts| health(&ts.world) < before),
            "the drudge hurts it"
        );
    }

    /// A drudge `above` levels over AI Player `bot`, set on it from `metres` east.
    fn a_drudge_on(l: &mut Loop, bot: ObjectGuid, above: i32, metres: f32) -> ObjectGuid {
        use empyrean_world::world_objects::{monster_awareness, monster_combat};
        let w = &mut l.ts.world;
        // Past its arrival grace.
        let long_ago = ai_players::now(w) - ai_players::ARRIVAL_GRACE - 1.0;
        w.ai_players
            .bots
            .get_mut(&bot.full())
            .expect("the bot")
            .appeared = long_ago;
        let level = w.objects.get(bot).and_then(|o| o.level()).expect("a level");
        let at = ai_players::walk::global(
            &w.objects
                .get(bot)
                .and_then(|o| o.location())
                .expect("placed"),
        );
        let spot = ai_players::walk::ground_at(w, at[0] + metres, at[1], 0.0);
        let mut o = empyrean_world::factories::world_object_factory::create_new_world_object_by_wcid_in_world(
            w,
            DRUDGE_SKULKER,
        )
        .expect("a drudge");
        o.set_property(empyrean_entity::enums::PropertyInt::Level, level + above);
        o.set_location(Some(spot));
        let drudge = o.guid;
        w.objects.insert(o).expect("new");
        assert!(empyrean_world::managers::landblock_manager::add_object(
            w, drudge, false
        ));
        monster_awareness::wake_up(w, drudge, false);
        monster_combat::set_attack_target(w, drudge, Some(bot));
        drudge
    }

    /// A town AI Player made a hunter on the ground it stands on, no more logins, and the real
    /// player well clear of it (so the monsters round it are its to fight).
    fn a_hunter_alone() -> (Loop, ObjectGuid) {
        let (mut l, bot) = holtburg_with_a_bot();
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        w.ai_players.pinned = true;
        // The real player 90 m from it, on its far side.
        let (b, me) = (
            ai_players::walk::global(&l.location_of(bot)),
            ai_players::walk::global(&l.location()),
        );
        let (dx, dy) = (me[0] - b[0], me[1] - b[1]);
        let len = dereth_primitives::num::math::hypotf(dx, dy).max(0.1);
        let w = &mut l.ts.world;
        let away =
            ai_players::walk::ground_at(w, b[0] + dx / len * 90.0, b[1] + dy / len * 90.0, 0.0);
        player_location::teleport(w, l.g, &away, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(1.0);
        let w = &mut l.ts.world;
        let at = w
            .objects
            .get(bot)
            .and_then(|o| o.location())
            .expect("placed");
        let g = ai_players::walk::global(&at);
        let b = w.ai_players.bots.get_mut(&bot.full()).expect("the bot");
        let mut hunt = ai_players::hunt::Hunt::new(
            u16::try_from(at.landblock_id().raw() >> 16).expect("a block"),
        );
        hunt.centre = [g[0], g[1]];
        hunt.arrived = true;
        b.hunt = Some(hunt);
        b.walk = None;
        let apart = l.location_of(bot).distance_to(&l.location());
        assert!(apart > 60.0, "the real player is {apart} m off");
        (l, bot)
    }

    /// A hunter set upon by a monster 20 or more levels above it runs straight away, out of its
    /// reach, and never takes it on; once clear and alive it goes back to its ground.
    #[test]
    fn a_hunter_runs_from_a_monster_far_above_it() {
        use empyrean_world::world_objects::monster_combat;
        let (mut l, bot) = a_hunter_alone();
        let drudge = a_drudge_on(&mut l, bot, ai_players::flee::MARGIN + 5, 10.0);
        let id = bot.full();
        let mut ran = false;
        let mut clear = false;
        for _ in 0..240 {
            l.advance(0.5);
            let b = &l.ts.world.ai_players.bots[&id];
            assert_ne!(
                b.hunt.as_ref().and_then(|h| h.target),
                Some(drudge),
                "it never takes the drudge on"
            );
            ran |= b.flee.from == Some(drudge);
            if ran && b.flee.from.is_none() {
                clear = true;
                break;
            }
        }
        let w = &l.ts.world;
        let chasing = monster_combat::attack_target(w, drudge);
        let d = l.location_of(bot).distance_to(&l.location_of(drudge));
        println!(
            "ran {ran}, clear {clear}, {d:.0} m apart, drudge after {chasing:?}: {:?}",
            ai_players::describe(w)
        );
        assert!(ran, "it ran from the drudge");
        assert!(clear, "it got clear");
        assert!(
            w.objects
                .get(bot)
                .is_some_and(|o| !monster_combat::is_dead(o)),
            "alive"
        );
        assert_ne!(chasing, Some(bot), "the drudge gave up on it");
        assert!(d > 18.0, "out of the drudge's awareness: {d} m");
        assert!(
            w.ai_players.bots[&id]
                .flee
                .feared
                .iter()
                .any(|(g, _)| *g == drudge),
            "it keeps away from the drudge a while"
        );
        // Then back to its ground.
        let centre = w.ai_players.bots[&id]
            .hunt
            .as_ref()
            .expect("a hunter")
            .centre;
        let from_centre = |l: &Loop| {
            let g = ai_players::walk::global(&l.location_of(bot));
            dereth_primitives::num::math::hypotf(g[0] - centre[0], g[1] - centre[1])
        };
        let off = from_centre(&l);
        let mut back = false;
        // At a walk in town, and it may stop to buff itself first.
        for _ in 0..420 {
            ai_players::planner::Planner::wait(&mut l.ts.world, Duration::from_secs(60));
            l.advance(1.0);
            if from_centre(&l) < 70.0 {
                back = true;
                break;
            }
        }
        assert!(
            back,
            "it goes back to its ground from {off:.0} m: now {:.0} m",
            from_centre(&l)
        );
    }

    /// A hunter set upon by a monster of its own level stands and fights it.
    #[test]
    fn a_hunter_fights_a_monster_of_its_level() {
        let (mut l, bot) = a_hunter_alone();
        let drudge = a_drudge_on(&mut l, bot, 0, 10.0);
        let id = bot.full();
        let mut fought = false;
        for _ in 0..60 {
            l.advance(0.5);
            let b = &l.ts.world.ai_players.bots[&id];
            assert_eq!(b.flee.flights, 0, "it does not run");
            let h = b.hunt.as_ref().expect("a hunter");
            if h.target == Some(drudge) && h.attacks > 0 {
                fought = true;
                break;
            }
        }
        assert!(
            fought,
            "it fights the drudge: {:?}",
            ai_players::describe(&l.ts.world)
        );
    }

    /// An AI Player in a real player's fellowship stays and fights a monster far above it.
    #[test]
    fn an_ai_player_in_a_fellowship_does_not_run() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        l.advance(1.0);
        assert!(
            l.ts.world.ai_players.bots[&bot.full()]
                .fellow
                .as_ref()
                .is_some_and(|f| f.in_fellowship),
            "it joined"
        );
        // Beside its player and past any arrival grace first (it may have arrived across town).
        assert!(
            l.ts.run_until(60.0, |ts| {
                let at = |g: ObjectGuid| ts.world.objects.get(g).and_then(|o| o.location());
                !ai_players::untouchable(&ts.world, bot.full())
                    && matches!((at(bot), at(me)), (Some(a), Some(b)) if a.distance_to(&b) < 20.0)
            }),
            "it came to its player"
        );
        let drudge = a_drudge_on(&mut l, bot, ai_players::flee::MARGIN + 5, 8.0);
        let mut fought = false;
        for _ in 0..40 {
            l.advance(0.5);
            let b = &l.ts.world.ai_players.bots[&bot.full()];
            assert_eq!(b.flee.flights, 0, "it does not run");
            fought |= b
                .fellow
                .as_ref()
                .is_some_and(|f| f.fight.target == Some(drudge));
            if fought {
                break;
            }
        }
        assert!(
            fought,
            "it fights the drudge: {:?}",
            ai_players::describe(&l.ts.world)
        );
    }

    /// Sets the `player_server_movement` option.
    fn server_movement(l: &mut Loop, on: bool) {
        assert!(empyrean_world::managers::property_manager::modify_bool(
            &l.ts.world,
            "player_server_movement",
            on
        ));
        empyrean_world::world_objects::player_tick::refresh_movement_options(&mut l.ts.world);
    }

    /// Whether `g`'s body runs or walks on its motion, and the forward command of its last
    /// motion: as the server has it, and as the real player last saw it since `mark`.
    fn motion_of(l: &Loop, g: ObjectGuid, mark: usize) -> (bool, u32, Option<u32>) {
        let w = &l.ts.world;
        let body = empyrean_world::physics::phys_ext::physics_obj(w, g)
            .is_some_and(|h| empyrean_world::physics::motion::moves_forward(w, h));
        let last = empyrean_world::world_objects::player_move::fields(w, g)
            .last_move_to_state
            .as_ref()
            .map_or(0, |m| m.raw_motion_state.forward_command.0);
        let seen = l
            .since::<MovementSetObjectMovement>(mark)
            .into_iter()
            .filter(|m| m.id.0 == g.full())
            .last()
            .and_then(|m| m.decoded_movement().ok())
            .map(|m| {
                m.body
                    .interpreted
                    .and_then(|i| i.forward_command)
                    .map_or(0, u32::from)
            });
        (body, last, seen)
    }

    /// Holtburg's Portal to Town Network, and the Town Network's landblock (a dungeon of portals).
    const TOWN_NETWORK_PORTAL: u32 = 43065;
    const TOWN_NETWORK: u32 = 0x0007;

    /// The player stands beside Holtburg's Portal to Town Network, `bot` (if any) coming up to
    /// them; answers the portal.
    fn beside_the_town_network_portal(l: &mut Loop, bot: Option<ObjectGuid>) -> ObjectGuid {
        l.admin_command("@teleloc 0xA9B40003 16.4 55.6 78.2");
        l.advance(1.0);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(2.0);
        if let Some(bot) = bot {
            let me = l.g;
            assert!(
                l.ts.run_until(60.0, |ts| {
                    let at = |g: ObjectGuid| ts.world.objects.get(g).and_then(|o| o.location());
                    matches!((at(bot), at(me)), (Some(a), Some(b)) if a.distance_to(&b) < 8.0)
                }),
                "its fellow came up to it: {:?}",
                ai_players::describe(&l.ts.world)
            );
        }
        *l.nearby_wcid(TOWN_NETWORK_PORTAL)
            .first()
            .expect("the Portal to Town Network")
    }

    /// The player uses `portal` as a client does, stepping in until it sends them, and comes out
    /// the other side.
    fn use_the_portal(l: &mut Loop, portal: ObjectGuid) {
        let portal_at = l.location_of(portal);
        let from = l.location().cell();
        l.action(&InventoryUseEvent {
            object: ObjectId(portal.full()),
        });
        let me = l.g;
        for _ in 0..60 {
            if l.ts
                .world
                .objects
                .get(me)
                .is_some_and(|o| o.wo.world_object.teleporting)
            {
                break;
            }
            let mut at = l.location();
            let (dx, dy) = (
                portal_at.position_x - at.position_x,
                portal_at.position_y - at.position_y,
            );
            let d = dx.hypot(dy);
            if d > 0.01 {
                let step = d.min(0.25);
                at.position_x += dx / d * step;
                at.position_y += dy / d * step;
            }
            l.action(&autonomous(&at));
            l.advance(0.1);
        }
        l.advance(1.0);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(1.0);
        assert_ne!(l.location().cell(), from, "through the portal");
    }

    /// The lines AI Player `bot` has said in fellowship chat since `mark`.
    fn said_since(l: &Loop, mark: usize, bot: ObjectGuid) -> Vec<String> {
        let name = player::player_name(&l.ts.world, bot).unwrap_or_default();
        l.since::<dereth_protocol::comms::CommunicationChannelBroadcastRecv>(mark)
            .into_iter()
            .filter(|m| {
                m.sender_name.trim_start_matches(ai_players::MARKER)
                    == name.trim_start_matches(ai_players::MARKER)
            })
            .map(|m| m.message)
            .collect()
    }

    /// AI Player `bot`'s trips through portal space since it logged in, and the portals and
    /// recalls it took on its journeys.
    fn trips(l: &Loop, bot: ObjectGuid) -> (u32, u32) {
        let b = &l.ts.world.ai_players.bots[&bot.full()];
        (b.trips, b.fellow.as_ref().map_or(0, |f| f.took))
    }

    /// A fellow whose player steps into a portal goes to that portal and uses it as a client's Use
    /// does, through the server's portal use, and comes out where they did; then it stands where
    /// it lands while they stand: its body does not run on, and the player does not see it
    /// running. Its only trip through portal space is that portal's.
    fn a_fellow_through_a_portal_stands_where_it_lands(on: bool) {
        let (mut l, bot, _) = holtburg_with_a_bot_from_the_academy();
        server_movement(&mut l, on);
        let me = l.g;
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        scripted(w);
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        if let Some(b) = w.ai_players.bots.get_mut(&bot.full()) {
            b.next_selfbuff = f64::MAX;
        }
        let portal = beside_the_town_network_portal(&mut l, Some(bot));
        let before = trips(&l, bot);
        use_the_portal(&mut l, portal);
        assert!(
            l.ts.run_until(30.0, |ts| {
                ts.world
                    .objects
                    .get(bot)
                    .and_then(|o| o.location())
                    .is_some_and(|b| b.indoors() && b.cell() >> 16 == TOWN_NETWORK)
                    && ts.world.ai_players.bots[&bot.full()].stage == Stage::InWorld
            }),
            "it followed: {:?}",
            ai_players::describe(&l.ts.world)
        );
        let used =
            l.ts.world
                .ai_players
                .portals_taken
                .get(&bot.full())
                .map(|t| t.portal);
        assert_eq!(used, Some(portal), "it used the same portal");
        let after = trips(&l, bot);
        assert_eq!(
            (after.0 - before.0, after.1 - before.1),
            (1, 1),
            "one trip, the portal's"
        );
        let mark = l.mark();
        l.advance(1.0);
        let landed = l.location_of(bot);
        let mut worst = 0.0f32;
        let mut moving = Vec::new();
        for i in 0..40 {
            l.advance(0.5);
            let d = landed.distance_to(&l.location_of(bot));
            worst = worst.max(d);
            let m = motion_of(&l, bot, mark);
            if m.0 || m.2.is_some_and(|c| (5..=7).contains(&c)) {
                moving.push((i, m));
            }
        }
        println!("server movement {on}: drifted {worst} m; moving {moving:?}");
        assert!(worst < 1.0, "it stood where it landed: {worst} m off");
        assert!(moving.is_empty(), "it does not run on: {moving:?}");
        assert!(
            l.location().distance_to(&l.location_of(bot)) < 8.0,
            "beside its player"
        );
    }

    #[test]
    fn a_fellow_through_a_portal_stands_where_it_lands_with_server_movement() {
        a_fellow_through_a_portal_stands_where_it_lands(true);
    }

    #[test]
    fn a_fellow_through_a_portal_stands_where_it_lands_without_server_movement() {
        a_fellow_through_a_portal_stands_where_it_lands(false);
    }

    /// How many times the server has sent `g` back to where its body stopped.
    fn sent_back(l: &mut Loop, g: ObjectGuid) -> u32 {
        l.ts.world.objects.get_mut(g).map_or(0, |o| {
            let b = o.sequences.get_current_sequence(
                empyrean_world::network::sequence::sequence_type::SequenceType::ObjectForcePosition,
            );
            u32::from(u16::from_le_bytes([b[0], b[1]]))
        })
    }

    /// A closed, unlocked door of the Academy with a cell a few metres to each side of it: the
    /// door and the two spots.
    fn an_academy_door(l: &Loop) -> Option<(ObjectGuid, Position, Position)> {
        let doors = l.nearby(|o| {
            o.biota.weenie_type == empyrean_entity::enums::WeenieType::Door
                && !o.is_open()
                && !o.is_locked()
        });
        for door in doors {
            let at = l.location_of(door);
            let yaw = 2.0 * dereth_primitives::num::math::atan2f(at.rotation_z, at.rotation_w);
            let (s, c) = (
                dereth_primitives::num::math::sinf(yaw),
                dereth_primitives::num::math::cosf(yaw),
            );
            for (ax, ay) in [(-s, c), (c, s)] {
                let side = |k: f32| {
                    let mut p = at;
                    p.position_x += ax * k;
                    p.position_y += ay * k;
                    let cell = ai_players::walk::cell_of(&l.ts.world, &p)?;
                    p.set_landblock_id(empyrean_entity::LandblockId::new(cell));
                    Some(p)
                };
                if let (Some(a), Some(b)) = (side(-4.0), side(4.0)) {
                    if a.cell() != b.cell() {
                        // As far past it as there is room, up to 10 m.
                        let b = [10.0, 8.0, 6.0]
                            .into_iter()
                            .find_map(|k| side(k).filter(|p| p.cell() != a.cell()))
                            .unwrap_or(b);
                        return Some((door, a, b));
                    }
                }
            }
        }
        None
    }

    /// The door between a fellow and its player in [`a_fellow_follows_through_a_door`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Door {
        /// Left open behind the player, the fellow following the player's path.
        Open,
        /// Closed behind the player, the fellow following the player's path.
        Closed,
        /// Closed, the fellow finding its own way to the player by a planned route.
        Routed,
        /// Closed and locked behind the player.
        Locked,
        /// Closed and locked behind the player, the key in the fellow's pack.
        Keyed,
        /// Closed behind the player, saying it cannot be used: a lever by the fellow opens it.
        Lever,
    }

    /// A fellow follows its player through a doorway of the Academy. An open or closed door: it
    /// comes through to them, opening a closed one, not stuck at it or sent back again and again.
    /// A locked one it has the key to it unlocks; one a lever works it pulls the lever for. A
    /// locked one it can't open: it stops trying, standing still rather than running at it, says
    /// so once however long it waits, and comes through once the player opens it.
    fn a_fellow_follows_through_a_door(on: bool, door: Door) {
        let (mut l, bot, academy) = holtburg_with_a_bot_from_the_academy();
        server_movement(&mut l, on);
        let me = l.g;
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        scripted(w);
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        // Buffed already: no round of buffing itself in the way.
        if let Some(b) = w.ai_players.bots.get_mut(&bot.full()) {
            b.next_selfbuff = f64::MAX;
        }
        // Both into the Academy, where no portal leads.
        player_location::teleport(&mut l.ts.world, me, &academy, false);
        player_location::teleport(&mut l.ts.world, bot, &academy, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(4.0);
        let (gate, a, b) = an_academy_door(&l).expect("a door between two rooms");
        let mark = l.mark();
        let gate_at = l.location_of(gate);
        let hold = |l: &mut Loop, secs: f64| {
            let now = ai_players::now(&l.ts.world);
            if let Some(b) = l.ts.world.ai_players.bots.get_mut(&bot.full()) {
                b.hold_until = now + secs;
            }
        };
        if door == Door::Routed {
            // The fellow on the near side, held; the player away, then past the door: a jump
            // that leaves no path to follow, so the fellow plans its way.
            assert!(
                academy.distance_to(&b) > 30.0,
                "the entrance is far from the door"
            );
            player_location::teleport(&mut l.ts.world, bot, &a, false);
            hold(&mut l, 4.0);
            l.advance(3.0);
            player_location::teleport(&mut l.ts.world, me, &b, false);
            l.advance(0.5);
            l.action(&CharacterLoginCompleteNotification);
        } else {
            // Both on the near side, the fellow beside its player; then the player goes through
            // the door while the fellow is held back.
            player_location::teleport(&mut l.ts.world, me, &a, false);
            l.advance(0.5);
            l.action(&CharacterLoginCompleteNotification);
            player_location::teleport(&mut l.ts.world, bot, &a, false);
            l.advance(3.0);
            hold(&mut l, 6.0);
            empyrean_world::world_objects::door::open(&mut l.ts.world, gate, me);
            l.advance(1.5);
            let steps = 16u8;
            for i in 1..=steps {
                let k = f32::from(i) / f32::from(steps);
                let mut at = a;
                at.position_x += (b.position_x - a.position_x) * k;
                at.position_y += (b.position_y - a.position_y) * k;
                at.position_z += (b.position_z - a.position_z) * k;
                if let Some(c) = ai_players::walk::cell_of(&l.ts.world, &at) {
                    at.set_landblock_id(empyrean_entity::LandblockId::new(c));
                }
                l.action(&autonomous(&at));
                l.advance(0.1);
            }
            if door != Door::Open {
                empyrean_world::world_objects::door::close(&mut l.ts.world, gate, me);
            }
            if matches!(door, Door::Locked | Door::Keyed) {
                if let Some(o) = l.ts.world.objects.get_mut(gate) {
                    o.set_is_locked(true);
                    o.set_lock_code(Some("ai-test-key".into()));
                }
            }
            if door == Door::Keyed {
                let w = &mut l.ts.world;
                let mut key = empyrean_world::factories::loot_generation_factory::create_random_objects_of_type(
                    w,
                    empyrean_entity::enums::WeenieType::Key,
                    1,
                )
                .pop()
                .flatten()
                .expect("a key");
                key.set_key_code(Some("ai-test-key".into()));
                let g = key.guid;
                assert!(w.objects.insert(key).is_ok(), "in the world");
                player_inventory::try_create_in_inventory_with_networking(w, bot, g)
                    .expect("packed");
            }
            if door == Door::Lever {
                let w = &mut l.ts.world;
                if let Some(o) = w.objects.get_mut(gate) {
                    o.set_item_useable(Some(empyrean_entity::enums::Usable::No));
                }
                let mut lever = empyrean_world::factories::loot_generation_factory::create_random_objects_of_type(
                    w,
                    empyrean_entity::enums::WeenieType::Switch,
                    1,
                )
                .pop()
                .flatten()
                .expect("a lever");
                lever.remove_property(empyrean_entity::enums::PropertyDataId::Spell);
                lever.set_activation_target(gate.full());
                lever.set_location(Some(a));
                let g = lever.guid;
                assert!(w.objects.insert(lever).is_ok(), "in the world");
                assert!(
                    empyrean_world::dispatch::enter_world::enter_world(w, g),
                    "the lever stands by the door"
                );
            }
        }
        l.advance(3.0);
        let back_before = sent_back(&mut l, bot);
        let mut arrived = None;
        let mut last_moving = None;
        for i in 0..60 {
            ai_players::planner::Planner::wait(&mut l.ts.world, Duration::from_secs(60));
            l.advance(0.5);
            let t = f64::from(i) * 0.5;
            if motion_of(&l, bot, 0).0 {
                last_moving = Some(t);
            }
            // Past the door, beside its player.
            let at = l.location_of(bot);
            let past = (at.position_x - gate_at.position_x) * (b.position_x - a.position_x)
                + (at.position_y - gate_at.position_y) * (b.position_y - a.position_y)
                > 0.0;
            if past && l.location().distance_to(&at) < 6.0 {
                arrived = Some(t);
                break;
            }
        }
        let back = sent_back(&mut l, bot) - back_before;
        let open = l.ts.world.objects.get(gate).is_some_and(|o| o.is_open());
        println!(
            "server movement {on}, {door:?}: arrived {arrived:?}, sent back {back}, last moving {last_moving:?}, door now open {open}, bot at {:?}",
            l.location_of(bot)
        );
        if door == Door::Locked {
            assert!(arrived.is_none(), "not through a locked door");
            assert!(
                last_moving.is_none_or(|t| t < 20.0),
                "it stopped running at the locked door: last moving at {last_moving:?} s"
            );
            assert!(back <= 2, "sent back {back} times");
            // Stuck a long while: it said so once, in plain words, and waits.
            l.advance(240.0);
            let lines = said_since(&l, mark, bot);
            println!("said {lines:?}");
            assert_eq!(lines.len(), 1, "said once: {lines:?}");
            assert!(
                lines[0].starts_with("I'm stuck behind a locked door")
                    && lines[0].ends_with("Can you open it for me?")
                    && !lines[0].contains('\u{2014}'),
                "{lines:?}"
            );
            assert!(
                l.location_of(bot).distance_to(&a) < 8.0,
                "it waited by the door"
            );
            // The player opens it: it comes through.
            if let Some(o) = l.ts.world.objects.get_mut(gate) {
                o.set_is_locked(false);
            }
            empyrean_world::world_objects::door::open(&mut l.ts.world, gate, me);
            assert!(
                l.ts.run_until(40.0, |ts| {
                    let at = |g: ObjectGuid| ts.world.objects.get(g).and_then(|o| o.location());
                    matches!((at(bot), at(me)), (Some(x), Some(y)) if x.distance_to(&y) < 6.0)
                }),
                "it came through once the door opened: {:?}",
                ai_players::describe(&l.ts.world)
            );
            return;
        }
        assert!(
            arrived.is_some(),
            "it came through the door: {:?}",
            ai_players::describe(&l.ts.world)
        );
        assert!(back <= 1, "sent back {back} times");
    }

    #[test]
    fn a_fellow_follows_through_a_closed_door_with_server_movement() {
        a_fellow_follows_through_a_door(true, Door::Closed);
    }

    #[test]
    fn a_fellow_follows_through_a_closed_door_without_server_movement() {
        a_fellow_follows_through_a_door(false, Door::Closed);
    }

    #[test]
    fn a_fellow_follows_through_an_open_door_with_server_movement() {
        a_fellow_follows_through_a_door(true, Door::Open);
    }

    #[test]
    fn a_fellow_follows_through_an_open_door_without_server_movement() {
        a_fellow_follows_through_a_door(false, Door::Open);
    }

    #[test]
    fn a_fellow_finds_its_way_through_a_closed_door_with_server_movement() {
        a_fellow_follows_through_a_door(true, Door::Routed);
    }

    #[test]
    fn a_fellow_finds_its_way_through_a_closed_door_without_server_movement() {
        a_fellow_follows_through_a_door(false, Door::Routed);
    }

    #[test]
    fn a_fellow_stops_at_a_locked_door_with_server_movement() {
        a_fellow_follows_through_a_door(true, Door::Locked);
    }

    #[test]
    fn a_fellow_stops_at_a_locked_door_without_server_movement() {
        a_fellow_follows_through_a_door(false, Door::Locked);
    }

    #[test]
    fn a_fellow_unlocks_a_door_it_has_the_key_to() {
        a_fellow_follows_through_a_door(false, Door::Keyed);
    }

    #[test]
    fn a_fellow_pulls_the_lever_of_a_door_that_cannot_be_used() {
        a_fellow_follows_through_a_door(false, Door::Lever);
    }

    /// A fellow and its player in the Academy (no portal leads in), the fellow beside them and
    /// buffed already, its lifestone in Holtburg.
    fn a_fellow_in_the_academy() -> (Loop, ObjectGuid) {
        let (mut l, bot, academy) = holtburg_with_a_bot_from_the_academy();
        let me = l.g;
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        scripted(w);
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        if let Some(b) = w.ai_players.bots.get_mut(&bot.full()) {
            b.next_selfbuff = f64::MAX;
        }
        // Its lifestone in Holtburg.
        let home = l.location_of(bot);
        if let Some(o) = l.ts.world.objects.get_mut(bot) {
            o.set_sanctuary(Some(home));
        }
        player_location::teleport(&mut l.ts.world, me, &academy, false);
        player_location::teleport(&mut l.ts.world, bot, &academy, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        assert!(
            l.ts.run_until(30.0, |ts| {
                ts.world
                    .objects
                    .get(bot)
                    .and_then(|o| o.location())
                    .is_some_and(|b| b.indoors() && b.landblock() == academy.landblock())
                    && ts.world.ai_players.bots[&bot.full()].stage == Stage::InWorld
            }),
            "it is in the Academy: {:?}",
            ai_players::describe(&l.ts.world)
        );
        l.advance(3.0);
        (l, bot)
    }

    /// Kills AI Player `bot` and waits for it to wake at its lifestone, outdoors; answers where.
    fn killed(l: &mut Loop, bot: ObjectGuid) -> Position {
        empyrean_world::world_objects::player_death::die_by_lifestone_command(&mut l.ts.world, bot);
        assert!(
            l.ts.run_until(30.0, |ts| {
                ts.world
                    .objects
                    .get(bot)
                    .and_then(|o| o.location())
                    .is_some_and(|b| !b.indoors())
                    && ts.world.ai_players.bots[&bot.full()].stage == Stage::InWorld
            }),
            "it woke at its lifestone: {:?}",
            ai_players::describe(&l.ts.world)
        );
        l.advance(2.0);
        l.location_of(bot)
    }

    /// A fellow killed where no way leads back (the Academy) wakes at its Holtburg lifestone, says
    /// once in plain words that it can't find a way back, and waits there however long, never
    /// sent anywhere; when its player comes to it, it rejoins them.
    #[test]
    fn a_fellow_with_no_way_back_says_so_once_and_waits() {
        let (mut l, bot) = a_fellow_in_the_academy();
        let mark = l.mark();
        let before = trips(&l, bot);
        let woke = killed(&mut l, bot);
        let mut drift = 0.0f32;
        for _ in 0..300 {
            l.advance(1.0);
            drift = drift.max(woke.distance_to(&l.location_of(bot)));
        }
        let lines = said_since(&l, mark, bot);
        println!("said {lines:?}");
        assert_eq!(
            lines,
            ["I can't find a way back to you from the Holtburg lifestone. Come and get me, or let me go."],
            "said once"
        );
        assert!(drift < 6.0, "it waited where it woke: {drift} m");
        let after = trips(&l, bot);
        assert_eq!(after.0 - before.0, 1, "its death's trip only");
        assert!(
            l.ts.world.ai_players.bots[&bot.full()]
                .fellow
                .as_ref()
                .is_some_and(|f| f.stranded.is_some()),
            "waiting"
        );
        // Its player comes to it.
        let at = ai_players::walk::global(&woke);
        let near = ai_players::walk::ground_at(&l.ts.world, at[0] + 15.0, at[1], 0.0);
        player_location::teleport(&mut l.ts.world, l.g, &near, false);
        l.advance(0.5);
        l.action(&CharacterLoginCompleteNotification);
        l.advance(10.0);
        let f = l.ts.world.ai_players.bots[&bot.full()]
            .fellow
            .clone()
            .expect("a fellow");
        assert!(f.stranded.is_none() && f.travel.is_none(), "it rejoined");
        let gap = l.location().distance_to(&l.location_of(bot));
        assert!(gap < 8.0, "it came to its player: {gap} m");
        assert_eq!(said_since(&l, mark, bot).len(), 1, "nothing more said");
    }

    /// A fellow killed in a dungeon by Holtburg (the Town Network, through Holtburg's portal)
    /// wakes at its Holtburg lifestone, tells the fellowship plainly it is heading back, and gets
    /// back to its player there as a player would: walking to Holtburg's portal and using it, or
    /// (`recall`) casting Portal Recall to the portal it last used; its only trips through portal
    /// space are its death's and those.
    fn a_fellow_killed_in_a_dungeon_gets_back(recall: bool) {
        let (mut l, bot, _) = holtburg_with_a_bot_from_the_academy();
        let me = l.g;
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        scripted(w);
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        if let Some(b) = w.ai_players.bots.get_mut(&bot.full()) {
            b.next_selfbuff = f64::MAX;
        }
        let home = l.location_of(bot);
        if let Some(o) = l.ts.world.objects.get_mut(bot) {
            o.set_sanctuary(Some(home));
        }
        let portal = beside_the_town_network_portal(&mut l, Some(bot));
        use_the_portal(&mut l, portal);
        assert!(
            l.ts.run_until(30.0, |ts| ts
                .world
                .objects
                .get(bot)
                .and_then(|o| o.location())
                .is_some_and(|b| b.cell() >> 16 == TOWN_NETWORK)),
            "it followed into the Town Network"
        );
        l.advance(3.0);
        let recall_spell = empyrean_entity::enums::SpellId::PortalRecall.0;
        if recall {
            empyrean_world::world_objects::player_spells::add_known_spell(
                &mut l.ts.world,
                bot,
                recall_spell,
            );
        }
        let knows = empyrean_world::world_objects::player_spells::spell_is_known(
            &l.ts.world,
            bot,
            recall_spell,
        );
        if !recall {
            // No portal to recall to: the walk and the portal.
            if let Some(o) = l.ts.world.objects.get_mut(bot) {
                o.set_last_portal_did(None);
            }
        }
        let mark = l.mark();
        let before = trips(&l, bot);
        let last_use = |l: &Loop| {
            l.ts.world
                .ai_players
                .portals_taken
                .get(&bot.full())
                .map(|t| t.when)
        };
        let used_before = last_use(&l);
        let woke = killed(&mut l, bot);
        let started = l.ts.seconds();
        let back = l.ts.run_until(600.0, |ts| {
            let at = |g: ObjectGuid| ts.world.objects.get(g).and_then(|o| o.location());
            ts.world.ai_players.bots[&bot.full()].stage == Stage::InWorld
                && matches!((at(bot), at(me)), (Some(a), Some(b)) if a.cell() >> 16 == TOWN_NETWORK && a.distance_to(&b) < 8.0)
        });
        // Out of portal space.
        l.advance(3.0);
        let lines = said_since(&l, mark, bot);
        println!(
            "from {woke:?}: back {back} after {} s; said {lines:?}",
            l.ts.seconds() - started
        );
        assert!(
            back,
            "it got back to its player: {:?}",
            ai_players::describe(&l.ts.world)
        );
        assert_eq!(lines.len(), 1, "one line: {lines:?}");
        assert!(
            lines[0].contains("lifestone") && !lines[0].contains('\u{2014}'),
            "it told the fellowship: {lines:?}"
        );
        let after = trips(&l, bot);
        let took = after.1 - before.1;
        println!(
            "trips {before:?} to {after:?}; journal {:?}",
            journal_of(&l, bot)
        );
        assert!(took >= 1, "it took a portal or recall back");
        assert_eq!(
            after.0 - before.0,
            1 + took,
            "its death's trip, then only the portals and recalls it took"
        );
        let portal_since = last_use(&l) != used_before;
        println!("knows Portal Recall {knows}; used a portal since {portal_since}");
        if !recall || !knows {
            assert!(
                portal_since,
                "it used the portal through the server's portal use"
            );
        }
        let skipped = l.ts.world.ai_players.bots[&bot.full()]
            .fellow
            .as_ref()
            .is_some_and(|f| f.skipped(recall_spell));
        println!("Portal Recall failed it: {skipped}");
        if recall && knows && !skipped {
            assert!(!portal_since, "it recalled rather than walk to the portal");
        }
    }

    #[test]
    fn a_fellow_killed_in_a_dungeon_gets_back_to_its_player_by_walking_and_portals() {
        a_fellow_killed_in_a_dungeon_gets_back(false);
    }

    #[test]
    fn a_fellow_killed_in_a_dungeon_gets_back_to_its_player_by_a_recall_it_knows() {
        a_fellow_killed_in_a_dungeon_gets_back(true);
    }

    /// A portal that turns a fellow away (one above its level) is said once, with why, as its
    /// player goes through; it stays where it is, never sent after them.
    #[test]
    fn a_portal_that_refuses_a_fellow_is_said_and_it_waits() {
        let (mut l, bot) = holtburg_with_a_bot();
        let me = l.g;
        let w = &mut l.ts.world;
        let have = u32::try_from(w.ai_players.bots.len()).expect("few");
        w.ai_players.max_total_override = Some(have);
        scripted(w);
        player_fellowship::fellowship_create(w, me, "Testers", true);
        player_fellowship::fellowship_recruit(w, me, Some(bot));
        if let Some(b) = w.ai_players.bots.get_mut(&bot.full()) {
            b.next_selfbuff = f64::MAX;
        }
        let portal = beside_the_town_network_portal(&mut l, Some(bot));
        if let Some(o) = l.ts.world.objects.get_mut(portal) {
            o.set_min_level(Some(500));
        }
        if let Some(o) = l.ts.world.objects.get_mut(me) {
            o.set_ignore_portal_restrictions(true);
        }
        let mark = l.mark();
        let before = trips(&l, bot);
        use_the_portal(&mut l, portal);
        for _ in 0..180 {
            l.advance(1.0);
        }
        let lines = said_since(&l, mark, bot);
        println!("said {lines:?}");
        assert_eq!(
            lines,
            ["I can't follow you through the Portal to Town Network. I need level 500 for the Portal to Town Network. Come and get me, or let me go."],
            "said once, with why"
        );
        assert_eq!(trips(&l, bot).0, before.0, "never sent");
        let at = l.location_of(bot);
        assert!(
            !at.indoors() && at.cell() >> 16 == 0xA9B4,
            "still by the portal in Holtburg: {at:?}"
        );
    }
}
