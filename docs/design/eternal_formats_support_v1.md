# Pauper, Legacy and Vintage card support

Status: design, 2026-10-26, revised after an adversarial review (Fable, same day; all six
required changes applied). Codex's FDN work (#110, PR #308) is unaffected.

## Goal and measure

"Support a format" means the kernel can play the decks people actually play in it. The
measure is the **playable metagame share**: the summed metagame percentage of archetypes
whose whole mainboard, and companion if the deck has one, is Full in the `eternal-fixtures`
build. Best-of-one mainboards come first, as in the roadmap; sideboards follow once a
format's mainboards are playable.

`python/tools/eternal_meta_census_v1.py` computes it from a committed snapshot
(`data/eternal_v1/meta_snapshot_mtggoldfish_20261026.json`: 153 archetypes, one
representative MTGGoldfish paper list each, with the companion named where a sideboard
holds one). The snapshot is refreshed when the metagame moves, and each wave's PR reports
the census before and after.

## Baseline (snapshot 2026-10-26, eternal build with an empty eternal registry)

| Format | Archetypes | Distinct cards | Full | FDN only | Missing | Playable share |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Pauper | 60 | 535 | 173 | 4 | 358 | 20.9% |
| Legacy | 60 | 563 | 62 | 1 | 500 | 0% |
| Vintage | 33 | 427 | 38 | 1 | 388 | 0% |
| All three | | 1,225 | 200 | 6 | 1,019 | |

"Full" counts the Pauper and Standard registries. "FDN only" cards have a program that has
to be copied into the eternal registry. Completing decks greedily by share per new card
needs these card counts (companions not yet required in this count):

| Format | 50% of field | 75% | 90% |
| --- | ---: | ---: | ---: |
| Pauper | 13 | 76 | 148 |
| Legacy | 95 | 181 | 277 |
| Vintage | 82 | 111 | 154 |

Legacy and Vintage share most staples, so the joint count is lower than the sum. About
37% of the Vintage field plays Lurrus as a companion, so Vintage's curve depends on
companion support.

## Catalog

All three formats share one build, `eternal-fixtures`. Its registry is the frozen 192-card
Pauper prefix, then the Standard registry unchanged, then `data/eternal_v1/cards_v1.json`.

- The feature enables `standard-magezero-fixtures` (and through it FDN rules code), as
  Standard enables FDN. Every Standard card keeps its id and program; the catalog hash
  differs (`kernel_carddb_eternal/v1`), so Standard identity tests are gated off in this
  build while the rest of the Standard suite runs on it in CI.
- The default Pauper build, its hash and every frozen store are unchanged. New Pauper cards
  go in the eternal file, since the Pauper registry is frozen.
- Eternal ids follow the 254 Standard definitions; the catalog test pins that count. A
  Standard append would shift eternal ids, which is acceptable only before the first
  eternal model trains. The eternal hash is pinned in a test once CI first reports it.
- FDN-only cards are copied into the eternal file. Some FDN programs are compiled only when
  `standard-magezero-fixtures` is off, so a copy could stay flagged Full with no behavior.
  Every copy therefore ships with a rules test compiled under `eternal-fixtures`, and the
  FDN cards gated that way (Herald of Eternal Dawn, Bloodthirsty Conqueror, Twinflame
  Tyrant, Elenda, Heraldic Banner, Ajani, Dwynen) are not copied until their gate is
  widened.

## Work order

Waves are ordered by share gained per card. Each wave is one PR (one coherent deliverable),
built and tested on hosted CI or under a HaleysPC reservation while the desktop is
reserved.

| Wave | Content | New cards | Result |
| --- | --- | ---: | --- |
| E0 | Feature, empty eternal registry, catalog test, session games, CI group, census | 0 | Infrastructure |
| E1 | Pauper close-ins: Mono-Red Madness, Rally, Grixis Affinity, Dimir Faeries, Grixis and Dimir Control | 14 | Pauper 21% to about 53% |
| E2 | Legacy Dimir Tempo and Izzet Delver: original duals, surveil lands, fetchlands, Wasteland, Force of Will, Daze, Thoughtseize, Fatal Push, Unholy Heat, Prismari Charm, the Baubles, Brazen Borrower, Dragon's Rage Channeler, Murktide Regent, Moonshadow, Nethergoyf, Orcish Bowmasters, Tamiyo, Bilbo | 27 and a token | Legacy 0% to 19.3% |
| E3 | Legacy combo decks: Doomsday, Sneak and Show, Aluren, Omni-Tell (Show and Tell, Sneak Attack, Omniscience, Aluren, Doomsday, Thassa's Oracle, Jace, Emrakul, Atraxa, Acererak and the three Forgotten Realms dungeons, Chrome Mox, Lion's Eye Diamond, The One Ring, Cavern of Souls, Misdirection, Flusterstorm, Veil of Summer) | 27 and four tokens | Legacy 19.3% to 33.5% |
| E4 | Vintage Jewel Shops and Mono-White Initiative: Power Nine (with Mana Crypt, Mana Vault and Sol Ring), Workshop, Academy, Strip Mine, Karakas, Urza's Saga, Time Vault, Tinker, Karn, Tezzeret, Phyrexian Metamorph, Coveted Jewel, Trinisphere, the Initiative creatures, Archon of Emeria, Clarion Conqueror, Chancellor of the Annex, Anointed Peacekeeper, Witch Enchanter; six shared cards come from E3 | 36 | Vintage 0% to 28.4% |
| E4b | Vintage Lurrus lists (Esper and Dimir Lurrus Control, Lurrus PO, Lurrus Breach, Jeskai Lurrus, 4c Psychic Frog): companions, Lurrus of the Dream-Den, Demonic Tutor, Mana Drain, Force of Negation, Gush, Dig Through Time, Treasure Cruise, Snapcaster Mage, Underworld Breach, Brain Freeze, Psychic Frog, Hexing Squelcher, Null Rod, Pithing Needle, Mox Opal and the rest of the lists | 29 and two tokens | Vintage 28.4% to 62.3% |
| E5b | Legacy Boros Energy, Beanstalk Control, Azorius and Jeskai Tempo, Esper Control, and the Eldrazi and Tron cards outside E5a: Plateau, Savannah, Scrubland, Snow-Covered Plains, Arid Mesa, Windswept Heath, Goblin Bombardment, Up the Beanstalk, Stifle, Consign to Memory, Galvanic Discharge, Wrath of the Skies, Terminus, Leyline Binding, Static Prison, Phelia, Quantum Riddler, Guide of Souls, Ocelot Pride, Ajani, Amped Raptor, Phlage, Sand Scout, Voice of Victory, Lazotep Quarry, Thought-Knot Seer, Reality Smasher, It That Heralds the End, Eldrazi Linebreaker, Wastescape Battlemage, Eldrazi Temple, Eye of Ugin, Abundant Countryside, Petrified Hamlet, Eldrazi Confluence | 35 and six tokens | Legacy 33.5% to 49.4% |
| E6a | Pauper Tron, Esper, Dimir and 4c Affinity, Esper Ephemerate, Mono-Blue Faeries, Mardu Synthesizer (and Azorius Gates): Abjure, Ancient Den, Archaeomancer, Behold the Multiverse, Bender's Waterskin, Bramble Wurm, Brinebarrow Intruder, Crop Rotation, Cryoshatter, Dispatch, Energy Refractor, Ephemerate, Ethereal Haze, Gearseeker Serpent, Ghostly Flicker, Glacial Floodplain, Grim Bauble, Hard Evidence, Kor Skyfisher, Moment's Peace, Mulldrifter, Mystical Teachings, Omen of the Dead, Prohibit, Prophetic Prism, Razortide Bridge, Remote Isle, Rustvale Bridge, Sewer-veillance Cam, Shattered Landscape, Stream of Thought, Tangle, Tangled Islet, Tithing Blade, Union of the Third Path | 35 and a token | Pauper 53.5% to 69.0% |
| E5a | Vintage Raker Shops, Oath of Druids, Paradoxical Outcome, Blue Tinker and Beseech Storm, Legacy Mystic Forge, and with E5b's cards Legacy Eldrazi and Tron: Mystic Forge, Bolas's Citadel, Yawgmoth's Will, Chalice of the Void, Sensei's Divining Top, Oath of Druids, Oko, Ugin, Kozilek's Command, Talon Gates of Madara and the rest of the lists | 28 and a token | Vintage 62.3% to 80.0%, Legacy 49.4% to 59.6% (after E5b) |
| E6b | Pauper Bogles, White Aggro, Rakdos Madness, Boros Moxite, Mono-White Aggro, Snacker Gates and Boros Synthesizer (and Azorius Faeries): Abundant Growth, Alms of the Vein, Ancestral Mask, Angelic Gift, Armadillo Cloak, Asgardian Citadel, Ash Barrens, Battle Screech, Benevolent Blessing, Boros Garrison, Bushwhack, Cartouche of Solidarity, Cliffgate, Dawnbringer Cleric, Demand Answers, Eagles of the North, Ethereal Armor, Fortress Kin-Guard, Gladecover Scout, Greatsword of Tyr, Guardians' Pledge, Heliod's Pilgrim, Idyllic Grange, Jagged Barrens, Kitchen Imp, Leonardo, Lunarch Veteran, Malevolent Rumble, Mana Tithe, Manor Gate, Martyr's Soul, Pursue the Past, Raffine's Informant, Ragged Short Spear, Rakdos Carnarium, Ramosian Rally, Rancor, Salt Road Packbeast, Search Party Captain, Sheltering Landscape, Silhana Ledgewalker, Slippery Bogle, Spider-Man, Spirit Link, Thraben Inspector, Utopia Sprawl, Vampire's Kiss, Wind-Scarred Crag | 48 and three tokens | Pauper 69.0% to 80.5% |
| E7a | Legacy Sewer-Cam combo, Rakdos Reanimator, The Epic Storm, Stiflenought, Mardu Energy, Affinity Stompy and Lands: Abhorrent Oculus, Animate Dead, Arena of Glory, Archon of Cruelty, Badlands, Blast Zone, Burning Wish, Cabal Therapy, Chromatic Star, Curie, Dark Depths, Dress Down, Echo of Eons, Emry, Exploration, Gaea's Will, Galvanic Relay, Gamble, Ghost Quarter, Goblin Engineer, Goblin Welder, Grafdigger's Cage, Griselbrand, Icetill Explorer, Kappa Cannoneer, Legion Extruder, Life from the Loam, Maze of Ith, Memory Guardian, Mox Diamond, Patchwork Automaton, Phyrexian Dragon Engine, Phyrexian Dreadnought, Pinnacle Emissary, Raucous Theater, Reanimate, Shadowspear, Shadowy Backstreet, Shallow Grave, Silent Clearing, Skateboard, Song of Creation, Sphere of Resistance, Taiga, The Tabernacle at Pendrell Vale, Thespian's Stage, Unmask, Verdant Catacombs, Wooded Foothills, Yavimaya | 50 and two tokens | Legacy 59.6% to 73.4% |
| E7b | Vintage Dredge, Counter-Vine, Blue Tempo, Lurrus DRS, Doomsday and RUG Control, and the artifact cards of Stiflenought, Sphere Shops and Sultai Psychic Frog: Abrupt Decay, Assassin's Trophy, Avatar of Burgeoning Echoes, Basking Rootwalla, Bayou, Bazaar of Baghdad, Blazing Rootwalla, Carnivorous Cultivator, Chain of Vapor, Collector Ouphe, Commandeer, Creeping Chill, Crucible of Worlds, Dack Fayden, Deathrite Shaman, Demonic Consultation, Golgari Grave-Troll, Golgari Thug, Golos, Grief, Hollow One, Ichorid, Karn, Argent Defender, Kishla Skimmer, Lodestone Golem, Master of Death, Mindbreak Trap, Minsc & Boo, Narcomoeba, Noxious Revival, Phyrexian Revoker, Prized Amalgam, Ragavan, Serum Powder, Shambling Shell, Silversmote Ghoul, Squee, Stinkweed Imp, Stonecoil Serpent, Subtlety, Thorn of Amethyst, Torpor Orb, Uro, Vengevine, Wrenn and Six | 45, two tokens and Enroot | Vintage 80.0% to 95.4% after E7a |
| E8b | Pauper Ruby Storm, Golgari Gardens, Familiars, Jeskai Ephemerate, Glintblade, Izzet Terror, Burn and Boros Bully (and Izzet Faeries, 4c Synthesizer): Accursed Marauder, Azorius Chancery, Contaminated Landscape, Crimson Fleet Commodore, Crossover Collaboration, Crypt Rats, Defile, Desert, Desperate Ritual, First Day of Class, Geothermal Crevice, Glimpse the Impossible, Glorious Gale, God-Pharaoh's Faithful, Goblin Anarchomancer, Goldmire Bridge, Goliath Paladin, Golgari Rot Farm, Haunted Mire, Heaped Harvest, Hickory Woodlot, Khalni Garden, Lonely Arroyo, Manamorphose, Meeting of Minds, Mirran Banesplitter, Mortuary Mire, Oroku Saki, Orzhov Basilica, Perilous Landscape, Rally the Peasants, Rancid Earth, Reckless Lackey, Ride's End, Sandstone Needle, Sea Gate Oracle, Seething Song, Seize the Storm, Skred, Snow-Covered Mountain, Sunscape Familiar, Thornscape Familiar, Twinned Vision, Volatile Fjord, Witch's Cottage, Wrenn's Resolve | 46 and two tokens | Pauper 80.5% to 90.4% |
| E8a | Legacy Death and Taxes (Yorion, black-white and mono-white), Hogaak Moonshadow, Jeskai, Azorius and Dimir Control, Saga and Beseech Storm, Reanimator and 8-Cast: Ad Nauseam, Aether Vial, Back to Basics, Bitter Triumph, Cabal Ritual, Canoptek Scarab Swarm, Chandra, Chill of Compliance, Cloak and Dagger, Dark Matter Manipulator, Dryad Arbor, Emperor of Bones, Erode, Flagstones of Trokair, Flickerwisp, Harbinger of the Seas, Hogaak, Infernal Tutor, Lich's Relic, Lion Sash, Loran of the Third Path, Meteor Sword, Mystic Sanctuary, Once Upon a Time, Overlord of the Balemurk, Pre-War Formalwear, Prismatic Vista, Rain of Filth, Recruiter of the Guard, Skyclave Apparition, Snow-Covered Swamp, Solitude, Stitcher's Supplier, Stoneforge Mystic, Supreme Verdict, Sylvan Safekeeper, Teferi, Time Raveler, Thought Monitor, Valgavoth's Lair, White Orchid Phantom, Wight of the Reliquary, Wishclaw Talisman, Yorion | 42 and two tokens | Legacy 73.4% to 83.5% |
| E9b | Pauper Turbo Fog, Gruul Ponza, Gruul Ramp, Food Gardens, 4c Pestilence and Esper Faeries, Pauper 4c Ephemerate (with E8a's cards), Vintage Scam, Eldrazi, Red Prison (with E8a's Once Upon a Time), Grixis Lurrus and Underworld Breach: Annoyed Altisaur, Arbor Elf, Arcane Denial, Bannerhide Krushok, Barrowgoyf, Black Dragon Gate, Boarding Party, Boggart Trawler, Boomerang Basics, Bridgeworks Battle, Castigate, Cauldron Familiar, Dauthi Voidwalker, Echoing Truth, Eldrazi Repurposer, Elvish Spirit Guide, Fog, Grapple with Death, Growth Spiral, Heritage Reclamation, Highland Forest, Jewel Thief, Mai, Momentum Breaker, Mwonvuli Acid-Moss, Mystical Tutor, Nutrient Block, Oswald Fiddlebender, Pestilence, Pieces of the Puzzle, Radiant Fountain, Ram Through, Respite, Secluded Courtyard, Simic Growth Chamber, Sowing Mycospawn, Step Through, Thermokarst, Thief of Existence, Thornwood Falls, Vampire Sovereign, Vraska's Final Mercy, Wild Growth, You Meet in a Tavern | 44 | Pauper 90.4% to 95.2%, Vintage 95.4% to 98.1% |
| E9a | Legacy Selesnya Depths, Red Stompy, LED Dredge, Cephalid Breakfast and Painter, and with E9b's cards Naya Initiative, Mono-Black Midrange and 60-card Death and Taxes: Anger, Ashen Rider, Blood Moon, Breakthrough, Bridge from Below, Broadside Bombardiers, Caves of Chaos Adventurer, Cephalid Coliseum, Cephalid Illusionist, Chaos Defiler, Echoing Deeps, Elvish Reclaimer, Endurance, Ensnaring Bridge, Eumidian Hatchery, Fury, Goblin Rabblemaster, Green Sun's Zenith, Grindstone, Horizon Canopy, Inquisition of Kozilek, Knight of the Reliquary, Legolas's Quick Reflexes, Loki, God of Mischief, Magus of the Moon, Mishra's Research Desk, Nomads en-Kor, Orim's Chant, Otherworldly Gaze, Ox of Agonas, Painter's Servant, Poxwalkers, Samwise the Stouthearted, Sejiri Steppe, Shatterskull Smashing, Shuko, Simian Spirit Guide, Sundering Eruption, Super Shredder, Tolaria, Undermountain Adventurer | 41 and two tokens | Legacy 83.5% to 90.0% (88.3% before E9b merged) |
| E5 | Pauper to 90%, Legacy and Vintage to 75%, then sideboards | about 350 | |

## Rules primitives

Derived from the missing cards of each wave's decks. Already in the engine and reused:
extra turns, initiative and dungeons, monarch, Phyrexian mana, delve, planeswalkers,
Sagas, transform, temporary control, flashback, affinity, ninjutsu, kicker, madness.

Turn identity (#741): `GameState::turn_key_v1()` and `state.turn` count rounds, so both
players' turns of one round share them, and raw `state.turn` also stays the same through an
extra turn. A record that means "this turn" (a once-each-turn budget, an "until end of turn"
effect, a draw-step marker) is keyed by `GameState::turn_id_v1()`, the turn key together with
the active player, or is cleared when each turn begins (the modules' `begin_turn`, run in
every untap step), never by the round number alone. Moon-Circuit Hacker's "unless it entered
this turn" reads the per-turn `entered_battlefield_this_turn` flag in builds with the Standard
catalog. The Pauper build keeps its round comparison unchanged; the two agree whenever Hacker
entered in its controller's own turn, and the Pauper pool has no way to make it enter in the
opponent's turn.

New, each built once in the first wave that needs it:

- E1: energy counters; replicate; cast-from-graveyard conditions (Plunder the Trollshaws);
  karoo lands; two-target spells. Built in `src/eternal_cards_v1.rs` and
  `build_eternal_v1.rs`: energy is `GameState::eternal_v1` with the
  `CostComponent::PayEnergyV1` cost; replicate announces its payment count like X and
  adds one cast trigger that copies the spell per payment; `StandardTargetV1::TwoCreaturesV1`
  lets two target words name one creature; `ManaAbilityAmountDef::FixedColorsV1` adds a
  fixed color bundle; the karoo return is a land choice on resolution.
- E2, built in `src/eternal_cards_v1.rs` and `build_eternal_v1.rs`: original duals use
  the existing two-type land mana; `LibraryCardFilter::CardWithAnySubtypeV1` lets
  fetchlands find any card with either land type; alternative costs that return a
  permanent (Daze) or exile a colored card from hand (Force of Will,
  `CostComponent::ExileCardFromHandWithColorV1`) are staged like other cast object
  costs; Nethergoyf's escape exiles cards until four card types are covered
  (`CostComponent::ExileOtherGraveyardCardsWithCardTypesV1`); delayed upkeep draws
  and Tamiyo's "until your next turn" attack trigger are delayed triggers owned by
  their source; delirium, revolt and Bowmasters' first-draw exception read live state
  or event history; planeswalker back faces enter with their loyalty; Bilbo casts from
  the graveyard through the resolution-cast path with costs paid. Moxen, Lotus,
  restricted mana and seeded coin flips move to E4.
- E3, built in `src/eternal_cards_v1/e3.rs`, `e3/dungeons.rs` and `build_eternal_v1.rs`:
  one typed resolution choice (`E3ChoiceV1`) that the interpreter stages through
  `EffectTargetSelectionPurpose::EternalV1`; targeted Storm copies that may choose new
  targets (Flusterstorm); spell retargeting (Misdirection); Doomsday and Thassa's Oracle
  library construction; Show and Tell's choices in turn order; free hand casts
  (`HandFreeCastV1`: Omniscience, Aluren with its flash timing); Sneak Attack's haste and
  end-step sacrifice; Emrakul's uncounterable cast trigger owning an extra turn like
  Temporal Manipulation, protection from colored spells, annihilator and graveyard
  shuffle; venturing through Lost Mine of Phandelver, Dungeon of the Mad Mage and Tomb
  of Annihilation (rooms sourced by the venturing card, completed on entering the
  bottommost room, Mad Wizard's Lair casting from hand during the resolution); modal
  double-faced land backs (Sink into Stupor); as-enters choices (Cavern of Souls'
  creature type and its uncounterable restricted mana, Soporific Springs); imprint
  (Chrome Mox); Lion's Eye Diamond's instant-speed mana; The One Ring's protection and
  burden counters. Chalice of the Void, naming a card and cost-tax statics are left to
  later waves.
- E4, built in `src/eternal_vintage_v1.rs` and `build_eternal_vintage_v1.rs`: fixed
  multi-mana rocks use the conditional tap yield (Tolarian Academy adds nothing without
  an artifact); Black Lotus and Coveted Jewel are rich mana abilities; Mana Crypt flips a
  seeded coin; Workshop's mana becomes restricted units only artifact spells spend
  (`ManaSpendRestrictionDef::ArtifactSpellV1`); Time Walk joins Temporal Manipulation's
  extra-turn scheduler and Time Vault's ability is scheduled the same way, while Time
  Vault's skip is chosen at the end step before its controller's turn and applied when
  that turn would begin; "doesn't untap" for both Vaults; Coveted Jewel's unblocked-attack
  trigger and Mana Vault's draw-step trigger are queued by engine hooks; Vexing Bauble and
  Void Mirror read the mana each cast spent; Trinisphere raises a spell's total to three;
  Archon of Emeria's cast limit and tapped nonbasic lands; Clarion Conqueror and Karn's
  "can't be activated" statics; Karn's wish reads S3's outside-the-game zone beside
  exile (empty in best-of-one mainboard sessions); Urza's Saga gains its
  chapter abilities; Phyrexian Metamorph enters as a copy the way Assimilation Aegis
  copies; Witch Enchanter's land face reuses E3's modal land back (Sink into Stupor);
  Anointed Peacekeeper names either face of any registry card by letter, then name;
  Chancellor of the Annex's opening-hand reveal is offered as the game's first upkeep begins.
  Companions (reveal, pay 3, put into hand) and Lurrus's graveyard casting move to E4b.
- E4b, built in `src/eternal_lurrus_v1.rs` and `build_eternal_lurrus_v1.rs`: a custom
  deck may name a companion (`CustomDeckV1::companion`, absent from the wire and every
  hash when unset), checked against its deck condition at reset and placed face up in
  exile, where observation v5 shows it; putting it into hand for {3} at sorcery timing is
  a special action offered as the companion's ability 0. Lurrus's once-per-turn
  graveyard permission is a `GraveyardPermissionV1` cast route tracked per Lurrus.
  Snapcaster Mage's flashback and Underworld Breach's escape are granted costs equal to
  the card's mana cost (plus three graveyard cards for escape); when several graveyard
  routes apply, one is offered (flashback, then permission, then escape). New cost
  families: returning N permanents with a filter as an alternative cost (Gush,
  `CostComponent::ReturnControlledPermanentsToOwnersHandV1`), "not your turn" alternative
  cost conditions (Force of Negation) and exiling graveyard cards for an activation
  (Psychic Frog). Converge reads the colors a cast spent (Prismatic Ending); per-slot
  two-target modes let a Wizard's controller choose two Flame of Anor modes; Mana Drain
  and Forth Eorlingas! queue delayed triggers from main-phase and combat-damage hooks;
  Hexing Squelcher grants "Ward--Pay 2 life" and makes its controller's spells
  uncounterable; Null Rod and Pithing Needle prohibit activations (the Needle names a
  card visible to its controller, or the back face of one in a public zone); Mox Opal's
  metalcraft gates its mana ability.
- E5b, built in `src/eternal_legacy_e5b_v1.rs` and `build_eternal_e5b_v1.rs`: casting
  during resolution with a cost (miracle, Amped Raptor) pays the mana or energy first,
  then casts through a typed selection; a miracle card's first draw offers its owner a
  reveal decision before its trigger is queued. Eldrazi Temple's second mana is a
  restricted unit only colorless Eldrazi spells spend
  (`ManaSpendRestrictionDef::ColorlessEldraziSpellV1`); sacrificing a creature is a mana
  ability cost (`ManaAbilityCostDef::TapSelfSacrificeControlledCreatureV1`, Lazotep
  Quarry), and an activation's X can read a graveyard card's mana value. Lazotep's
  copies and Guide of Souls' flying counter use the creature upgrade layer. Thought-Knot
  Seer reuses the linked hand exile; Leyline Binding and Static Prison reuse exile until
  the source leaves. New target shapes: up to one other nonland permanent, a triggered
  ability or colorless spell (Consign to Memory), and creatures then nonland permanents
  (Eldrazi Confluence). Reality Smasher's "becomes the target" trigger, Quantum Riddler's
  draw replacement, Voice of Victory's cast prohibition, Petrified Hamlet's named land
  (abilities off, taps for colorless), Static Prison's upkeep payment and Ocelot Pride's
  city's blessing are engine hooks. Wastescape Battlemage's {1}{U} kicker is modeled as
  an alternative cost of {2}{C}{U}, so a free cast cannot add only that kicker.
- E6a, built in `src/eternal_pauper_e6a_v1.rs` and `build_eternal_e6a_v1.rs`: fogs are
  turn-bound prevention records the damage replacement pass reads (all combat damage, or
  all damage creatures would deal); Tangle also marks each attacking creature to skip its
  next untap. Flicker exiles, then returns under the owner (Ephemerate) or the spell's
  controller (Ghostly Flicker, with a new two-distinct-target shape over artifacts,
  creatures and lands you control). Rebound marks a resolving spell cast from hand, the
  spell departure hook exiles it, and its owner's next upkeep queues a trigger that offers
  E5b's paid resolution cast. Evoke is an alternative cost plus an entry trigger whose
  condition reads the recorded evoked cast. Foretell is a special action offered as the
  hand card's ability 0 (as companions are): it pays {2} during its owner's turn, exiles
  the card face down (only its owner may look) and grants a later-turn exile cast
  permission; `AltCostCondition::ForetoldV1` and a quote hook make the foretell cost the
  only way to cast it from exile. Bender's Waterskin untaps in the other player's untap
  step; Tithing Blade's craft takes a creature as material
  (`ExileCraftArtifactMaterial` reads the material type per card); Cryoshatter's trigger
  on its creature becoming tapped or being dealt damage is queued by a hook. Other new
  shapes: sacrificing a blue permanent (`PermanentFilter::BlueV1`), an instant-or-flash
  library search (`LibraryCardFilter::InstantOrFlashV1`) and Stream of Thought's choice
  of up to four graveyard cards to shuffle back (`E3ChoiceKindV1::E6aV1`).
- E7a, built in `src/eternal_legacy_e7a_v1.rs` and `build_eternal_e7a_v1.rs`: land
  play limits and graveyard land plays (Exploration, Icetill Explorer, Song of Creation)
  are engine hooks, as are Sphere of Resistance's spell tax, Grafdigger's Cage's entry
  replacement and cast prohibition, Maze of Ith's two-way combat damage prevention,
  Shadowspear's keyword loss, Dress Down's removal timestamp and Yavimaya's granted
  Forest type and {G}. "Becomes a copy" of a battlefield permanent swaps the card
  definition and keeps a copy record that reverts before the permanent leaves;
  Thespian's Stage keeps its own ability one past the copied ability list, and Curie
  keeps its draw trigger. Dark Depths' ice counters live in module state and its state
  trigger is pushed directly to the pending triggers. Animate Dead enters enchanting a
  graveyard card (an SBA exemption) and its entry trigger returns and attaches it.
  Life from the Loam's dredge 3 is E7b's dredge (`eternal_vintage_e7b_v1::dredge`), and
  Sphere of Resistance's tax shares E7b's spell-tax hook. A printed Mox Diamond
  asks for a land before it moves when cast, put in by Show and Tell or
  Goblin Welder, or returned from exile by Phelia.
  The controller can discard a land to let it enter. Otherwise it goes
  straight to its owner's graveyard or stays there.
  Only replacement effects already present can change that destination.
  A Mox put onto the battlefield from a library by Tinker, Urza's Saga
  or another effect still asks after entry (#1764). FlatV9 has no
  positionless reference for the printed card once the search ends.
  Declining makes it leave again, so abilities can see both moves.
  Token copies created by Fractured Identity also ask after entry.
  Suspend (Gaea's
  Will) and Arena of Glory's exert mana are no-stack actions offered as ability 0;
  Arena's {R}{R} goes to the restricted pool so a creature spell paid with it gains
  haste. Manifest dread puts a face-down 2/2 without ward. Improvise is the convoke
  payment over artifacts paying generic mana only. Blast Zone's X is one ability per X
  from 0 to 7. Burning Wish reads S3's outside-the-game zone. Cabal Therapy names a card
  by first letter, then name. Resolution choices (Ghost Quarter, Gamble, Goblin
  Engineer, Archon of Cruelty, Phyrexian Dreadnought, manifest dread) use
  `E3ChoiceKindV1::E7aV1`.
- E5a, built in `src/eternal_e5a_v1.rs` (with `choices`, `permissions`, `phasing`,
  `statics` and `triggers` submodules) and `build_eternal_e5a_v1.rs`: casting the top
  card of the library is a new cast route (`SpellCastRouteV4::LibraryPermissionV1`,
  recorded per library incarnation so a spell keeps it on the stack); Mystic Forge
  allows artifact and colorless spells, Bolas's Citadel any spell for life equal to its
  mana value (the mana cost is waived like Omniscience's, X is 0) and land plays from
  the top. Yawgmoth's Will joins the graveyard cast grants, adds graveyard land plays
  and exiles cards headed to its controller's graveyard through the zone-change
  replacement hook Suplex's "exile it instead" also uses. Phasing moves a permanent and
  its attachments out of every zone list under the command-zone marker, keeping its
  incarnation, until its controller's next untap step. Serra's Emissary's protection
  from a card type covers targeting, damage and blocking for its controller and their
  creatures. Oko's Elks lose their abilities through the removal timestamp, become
  creatures only, green Elks and base 3/3. Chalice of the Void enters with X charge
  counters and reuses Vexing Bauble's "counter that spell" binding. Kozilek's Command's
  six pairs of modes use per-slot targets, and X may not be less than the targeted
  creature's mana value or the number of graveyard targets (X is announced after
  targets here). The E3 choice framework carries this wave's resolution choices
  (Beseech the Mirror's search and free cast from the hand, Flash, Vampiric Tutor,
  Ugin's search). Oath of Druids and Forbidden Orchard are hook-queued triggers;
  Urza's Workshop's two colorless abilities are one with the larger yield.
  Extrapolate the Impossible, like Karn's wish, reads S3's outside-the-game zone (empty
  in a best-of-one mainboard game). Kozilek's Command is a Kindred Eldrazi instant (the
  Kindred type arrived later, with #716; see "Kindred card type" under Vintage Cube).
- E8b, built in `src/eternal_pauper_e8b_v1.rs` and `build_eternal_e8b_v1.rs`: splice
  onto Arcane is announced like replicate's count (the spliced Desperate Rituals in hand,
  capped by that count), paid as one {1}{R} per splice, revealed to the opponent, and
  every Arcane spell's program ends with the spliced "Add {R}{R}{R}" leaf. Teamwork is an
  alternative cost (`AltCostCondition::TeamworkV1`) whose creatures, total power N or
  more, are chosen through the convoke selection and pay no mana; the spell reads its
  finalized method. Static reductions by spell color (Goblin Anarchomancer, the
  Familiars) join each selected cost's own reduction, so convoke, flashback and
  alternative costs get them too; Ride's End's reduction is a target-dependent
  `DynamicCountDef::SpellTargetsTappedPermanentV1`. Depletion counters live in module
  state: the lands enter with two, their rich mana ability is blocked without one and
  removes one after tapping, then sacrifices the land at zero. "The Ring tempts you"
  keeps a per-player level and Ring-bearer: legendary (an `effective_supertypes` hook)
  and unblockable by greater power, the attack loot, the end-of-combat sacrifice of its
  blockers (a new end-of-combat step hook) and the combat damage drain. First Day of
  Class registers an "enters this turn" trigger; Glimpse the Impossible's next-end-step
  trigger moves its still-exiled cards and makes a Spawn for each; Heaped Harvest's
  "when you sacrifice it" reads `Sacrificed` events; Seize the Storm's Elemental is a
  characteristic-defining token; Desert's ability is gated to the end of combat step;
  Twinned Vision's discard belongs to its flashback only and it reads the cast origin;
  Geothermal Crevice's sacrifice ability is an additional fixed-bundle mana ability.
  Crypt Rats' X is one ability per X from 1 to 10, each costing X black mana. Learn
  reads S3's outside-the-game zone for a Lesson, or discards a card to draw a card.
- E6b, built in `src/eternal_pauper_e6b_v1.rs` and `build_eternal_e6b_v1.rs`: creature
  Auras reuse `AuraCreatureStatic`, and an engine hook multiplies Ancestral Mask's and
  Ethereal Armor's bonus by their enchantment counts. Auras that enchant a land or a
  creature you control (Abundant Growth, Utopia Sprawl, Cartouche of Solidarity) use the
  Standard Aura entry with an enchant-rule hook; Abundant Growth grants its land an
  any-color mana ability through the granted-mana hook, and Utopia Sprawl adds its chosen
  color whenever its Forest is tapped for mana (a triggered mana ability, resolved at
  once). "As this Aura enters, choose a color" is an option list before the Aura enters.
  Benevolent Blessing's protection from a color is checked for targeting, blocking and
  damage, and its 704.5m check keeps the Blessing controller's own Auras and Equipment.
  Spirit Link's and Armadillo Cloak's damage triggers and Rancor's return are queued or
  ordinary triggers. New alternative-cost conditions: web-slinging (return a tapped
  creature), sneak (castable during the declare blockers step by returning an unblocked
  attacker; the spell enters tapped and attacking) and disturb (a graveyard permission
  whose only cost is the disturb cost; the spell enters transformed, and Luminous Phantom
  is exiled instead of going to a graveyard). `CostComponent::TapUntappedControlledPermanentsV1`
  pays Battle Screech's flashback; Demand Answers' "sacrifice an artifact or discard a
  card" is a choice between two additional costs, carried as its two modes (see "Choice
  between additional costs" under Vintage Cube; before #715 the sacrifice was an alternative
  cost). Connive and Malevolent Rumble's reveal use
  `E3ChoiceKindV1::E6bV1`; endure is an option list; Dawnbringer Cleric is a modal entry
  trigger; Greatsword of Tyr's attack trigger, Idyllic Grange's "enters untapped" and
  Martyr's Soul's "no tapped lands" are E6b trigger conditions. New target shapes: a
  Forest, and up to one creature the defending player controls.
- E7b, built in `src/eternal_vintage_e7b_v1.rs` (with `dredge`, `statics` and `targets`
  submodules) and `build_eternal_e7b_v1.rs`: dredge (702.52) replaces any draw an effect
  makes inside the resumable interpreter (a drawing program moves there while some
  player can dredge) with a typed choice, and the draw step's draw waits as an as-enters
  style decision; the mill is one batch, then the card returns to hand. Cards milled from
  the library trigger from the graveyard (Narcomoeba, Creeping Chill); graveyard upkeep
  and end-step triggers return Ichorid, Squee, Master of Death and Silversmote Ghoul;
  Prized Amalgam, Vengevine and Kishla Skimmer are hook-queued triggers, and "the next end
  step" returns (Amalgam, dash) wait in state. Evoke by exiling a colored card is an
  alternative cost plus E6a's evoked-entry sacrifice (Grief, Subtlety); dash and "an
  opponent cast three spells" are new alternative-cost conditions, and
  `CostComponent::ExileCardsFromHandWithColorV1` pays Commandeer. Commandeer changes a
  spell's controller (its cast route keeps the caster) and offers each target slot again;
  Mindbreak Trap exiles spells; Subtlety's spell departure can go to the library bottom;
  Chain of Vapor copies the resolving spell for the permanent's controller. Statics:
  Thorn of Amethyst and Lodestone Golem tax spells by type, Torpor Orb and Karn, Argent
  Defender suppress entry triggers in the trigger collection, Collector Ouphe and
  Phyrexian Revoker prohibit activations (mana abilities included), Crucible of Worlds
  adds graveyard land plays, Stonecoil Serpent has protection from multicolored for
  targeting, blocking and damage, and Golgari Grave-Troll's regeneration shield replaces
  destruction by effects and by lethal damage. Planeswalkers: Dack Fayden's and Wrenn and
  Six's emblems, Minsc & Boo's reflexive trigger, empower Jace's planeswalker token, and
  Avatar of Burgeoning Echoes' -10 granted one index past a planeswalker's printed
  abilities. Hollow One counts discards (cycling included) per turn. New target shapes
  cover graveyard cards of a type, any number of spells, a creature or planeswalker spell,
  a permanent an opponent controls and a creature with trample or haste. Serum Powder's
  exile-and-redraw is offered before each London mulligan choice while it is in hand.
  Carnivorous Cultivator enters prepared: a copy of its prepare spell (Enroot, a registry
  card in no deck) is created in exile, castable by the creature's controller through an
  exile play permission; casting it unprepares the creature, and the copy ceases to exist
  when the creature leaves or the copy leaves exile and the stack. Library searches gained
  a graveyard destination. Wrenn and Six's emblem grants retrace as a graveyard cast permission whose quote adds
  `CostComponent::DiscardLandCardsV1` (a land card chosen privately from hand); a card
  another permission already lets its owner cast (Snapcaster's flashback, Yawgmoth's
  Will) is cast through that permission instead, and retrace is not combined with a
  second object-choosing cost (an alternative or additional cost that picks objects).
- E8a, built in `src/eternal_legacy_e8a_v1.rs` (with `statics` and `targets` submodules)
  and `build_eternal_e8a_v1.rs`: Yorion's companion condition (80 cards) reuses the Lurrus
  companion action. "Return at the beginning of the next end step" (Flickerwisp, Yorion)
  and Emperor of Bones' end-step sacrifice wait in module state and are queued as delayed
  triggers; one created during an end step waits for the next. Hogaak's "you can't spend
  mana" is a convoke alternative cost whose payment taps creatures for its hybrid pips and
  generic mana and delves graveyard cards for the rest, plus a graveyard cast permission.
  Teferi, Time Raveler restricts opponents' cast timing and gives sorcery flash; Harbinger
  of the Seas reuses the removal timestamp and land subtype hooks and grants {U}; Back to
  Basics is an untap-step prohibition. Rain of Filth lets a player sacrifice a land for
  {B} without using the stack, even if the land is tapped. The action follows its
  printed abilities or uses slot 250 when another ability occupies that position,
  such as a retained Stage copy ability or a Viridian Longbow shot (#1375).
  A later Alpine Moon naming the land, or Dress Down on a creature land, suppresses
  the grant. Spreading Seas and Blood Moon leave it intact. Each Rain renews the
  grant on the lands its caster controls when it resolves. An older save without
  timestamps treats the grant as earlier than any active removal (#1389).
  Chandra, Chill of Compliance adds restricted mana (`ManaSpendRestrictionDef::NoncreatureSpellV1`),
  stun counters and a spell-cast emblem. Once Upon a Time adds
  `AltCostCondition::FirstSpellThisGameV1`. Reconfigure (Lion Sash) is attach and unattach
  abilities with a type override while attached; Wishclaw Talisman's wish counters live in
  module state and are removed as the ability is paid. Cloak and Dagger's target pair (an
  opponent, then up to one of their creatures) is a per-slot target shape, and its exile
  lasts until it leaves the battlefield; Skyclave Apparition's Illusion takes its power and
  toughness from the exiled card's mana value. Resolution choices (Infernal Tutor,
  Stoneforge Mystic, Recruiter of the Guard, Aether Vial, Yorion, Emperor of Bones, Erode,
  Overlord of the Balemurk, Wishclaw Talisman) use `E3ChoiceKindV1::E8aV1`. Valgavoth's
  Lair's color is an entry-choice decision.
- E9b, built in `src/eternal_e9b_v1.rs` (with a `targets` submodule) and
  `build_eternal_e9b_v1.rs`: cascade is a cast trigger that exiles until a nonland card
  with a lower mana value, offers E5b's resolution cast without paying its mana cost,
  then puts every card still exiled on the bottom in a random order. Dauthi Voidwalker's
  replacement joins the zone-change hook Yawgmoth's Will uses and records void counters
  by exile incarnation; its ability grants a free exile play permission (a land play for
  a land). Shadow is a blocker rule (`blocker_allowed`). Elvish Spirit Guide's mana
  ability is performed without the stack, offered as its hand ability 0 like Arena of
  Glory's. Mai's "whenever a player casts", Barrowgoyf's combat damage mill, Pestilence's
  end step sacrifice, Thief of Existence's gained leaves trigger and Arcane Denial's
  next-upkeep draws are hook-queued triggers; Barrowgoyf's stats are a
  characteristic-defining ability over all graveyards. Momentum Breaker's "Start your
  engines!" is the Standard speed designation, so speed increases through its trigger.
  Sowing Mycospawn's kicked cast trigger reuses E5b's kicked cast condition; Wild Growth
  joins E6b's land Auras and Utopia Sprawl's mana hook; Boggart Trawler and Bridgeworks
  Battle reuse E3's modal double-faced land backs. Secluded Courtyard chooses its creature
  type as Cavern of Souls does (from the creature cards its controller owns) and its
  restricted mana pays for creature spells of that type the same way, or for an ability of
  a creature source of that type through the activation planner. New target shapes: a creature you
  control then up to one you don't, two different creatures, and up to one opponent's
  noncreature, nonland permanent with mana value N or less; new library filters: an
  instant or sorcery card and a card with a subtype (wizardcycling). Resolution choices
  use `E3ChoiceKindV1::E9bV1`. Arcum's Astrolabe is not in this wave (its {S} cost needs
  mana from a snow source, which the mana pool does not track), so Vintage Lurrus Vault
  Key stays unplayable.

- E9a, built in `src/eternal_legacy_e9a_v1.rs` (with `statics` and `targets` submodules)
  and `build_eternal_e9a_v1.rs`: divided damage is announced with the targets, one point
  per pick (601.2d): Fury picks four times among creatures and planeswalkers, a creature
  picked again taking another point; Shatterskull Smashing, whose X is announced after its
  targets here, picks its first target k times and may pick a second target once, which is
  dealt the rest, and X may not leave the second target nothing (`minimum_x`; at most 16
  picks). Blood Moon and Magus of the Moon share wave E8a's land-type change with Harbinger
  of the Seas, the later timestamp winning. Painter's Servant's color is an as-enters choice
  (Valgavoth's Lair's) that `object_color_mask`, the Blasts' color checks and the other
  direct color reads add. Split second blocks casting and every activation but mana
  abilities and special actions. Cephalid Illusionist's and Loki's "becomes the target"
  triggers read each finished targeting, players included; Legolas's Quick Reflexes grants a
  "becomes tapped" trigger to any creature. Nomads en-Kor's shield moves one point of the
  next damage to its target; Cephalid Illusionist reuses the fog-style combat prevention;
  Sejiri Steppe adds to Benevolent Blessing's protection mask. Ensnaring Bridge and kicked
  Orim's Chant are attack restrictions, Orim's Chant and split second cast prohibitions,
  Goblin Rabblemaster a combat requirement and Sundering Eruption a block restriction.
  Echoing Deeps' copy is chosen before trigger collection, so the copied land's entry
  triggers and counters apply. Eumidian Hatchery's hatchling counters, Ox of Agonas' escape
  counter, Green Sun's Zenith's shuffle into the library (a spell-departure hook), Simian
  Spirit Guide's hand mana (a special action like Elvish Spirit Guide's), Grindstone's
  repeated mill, Breakthrough's keep and Mishra's Research Desk's play permission are
  module hooks; Anger's haste works from the graveyard. Resolution choices use
  `E3ChoiceKindV1::E9aV1`. Tolaria's banding loss changes nothing: no card here has
  banding.

- S1a, built in `src/eternal_sideboard_s1a_v1.rs` (with `statics` and `targets` submodules)
  and `build_eternal_s1a_v1.rs`, linked late in the recipe chains (before S1b and E9b): Legacy
  sideboard cards. Rest in Peace, Leyline of the Void and Containment Priest join the zone-change
  replacement hook Dauthi Voidwalker uses (exile instead of a graveyard; exile a nontoken
  creature entering from anywhere but the stack). Leyline's opening-hand permission is offered
  as the first upkeep begins, as Chancellor of the Annex's reveal is. Disruptor Flute names a
  card as Anointed Peacekeeper does: spells with the name cost {3} more (own-spell increase) and
  its non-mana activated abilities are prohibited like Pithing Needle's. Choke is an untap-step
  prohibition, Defense Grid a spell tax by the caster's turn, Dread of Night a power/toughness
  modifier. Mass effects (Rough // Tumble, a split card through the Adventure form; Brotherhood's
  End; Meltdown; Serenity; Massacre's -2/-2 on exact incarnations) are `S1aOpV1` leaves, and
  Massacre adds `AltCostCondition::OpponentPlainsYouSwampV1`. Lavinia's cast restriction is a
  cast prohibition (X judged as 0), and her counter reads the mana a cast spent
  (`payment.commit`), recorded only while she is in play. Carpet of Flowers is queued by the
  main-phase hook as a choice of color and amount, clamped to the Islands at resolution.
  Surgical Extraction now offers a native optional subset of matching cards in the owner's
  graveyard, hand and library, then shuffles even when zero cards were chosen. Its scoped
  JSONL search look contains the chooser's full hand and library name multisets; surviving
  hand knowledge uses the existing observer-only ledger. Native qualification is pending.
  New target shapes: noncreature artifact or enchantment, black or red permanent,
  creature with power or toughness 1 or less, up to two artifacts and/or enchantments, an
  enchantment, instant or sorcery spell, and a non-basic-land card in a graveyard.

  Partial: Surgical Extraction remains unqualified for ordinary Full-deck admission while
  its native choice, restore, disclosure and transport checks are pending. Frozen infoset
  and search consumers refuse its active search. Lavinia's source repair checks selected X and spell
  characteristics in the shared payment quote, including casts made during resolution. Its paid
  both-seat X, Bestow, split, overload, Room, cascade, Madness and graveyard-cast checks remain unqualified;
  Lavinia stays Partial. Mana value ignores alternative payments and includes announced X, as stated
  in the [Ravnica Remastered rulings](https://media.wizards.com/2023/downloads/RVR_Release_Notes_XrN0zlJaFn/EN_MTGRVR_ReleaseNotes_20231120.pdf).
  The native opening profile puts Leyline of the Void's opening action before
  the first turn under rule 103.6. Legacy starts retain their first-upkeep behavior.
  [Comprehensive Rules](https://media.wizards.com/2026/downloads/MagicCompRules%2020261106.txt)

  Left out of the wave: Damping Sphere (its land replacement spans the mana planner and
  every mana yield path), Collective
  Brutality (escalate), Stronghold Gambit (added in S1o), Alpine Moon, Ghost Vacuum, Drop of Honey, Triumph
  of Saint Katherine (miracle is Terminus-only and its cost needs generic mana) and From the
  Ashes.
- S1b, built in `src/eternal_sideboard_s1b_v1.rs` (with a `targets` submodule) and
  `build_eternal_s1b_v1.rs`, linked last in the recipe chains (after S1a, before E9b; E6a's
  kicker cost after S1d; E7a's alternative and ward costs): 26 of the 37 remaining Legacy
  sideboard cards, the ones whose programs fit the existing primitives. Storm gains Grapeshot and Empty the Warrens
  (E3's list) and dredge gains Shenanigans (E7b's table). Toxic Deluge's "pay X life" is
  announced like Sickening Dreams' discard count (X up to the caster's life) and the life is
  paid as the cast completes. Stony Silence reuses Null Rod's activation prohibition, and
  Metallic Rebuke joins Kappa Cannoneer's improvise. Deafening Silence counts noncreature
  spells per player and turn in module state (spells cast before it entered count);
  Gaddock Teeg (new Kithkin and Advisor subtypes, stable ids 320 and 321), Meddling Mage and
  Deafening Silence add to the E7a cast prohibition hook. Meddling Mage names a nonland card as
  its resolving creature spell enters (Anointed Peacekeeper's letter, then name choice), so a
  Mage that enters any other way names nothing. Sailors' Bane's reduction joins the spell cost
  reductions of E8b and P1a. Temporary Lockdown and Perilous Snare use the linked "until this
  leaves" exile (Lockdown records one link per exiled permanent). Perilous Snare starts the
  Standard speed designation and its counter ability is gated to speed 4 by the activation
  restriction hook. Tourach, Dread Cantor sees opponents' discards through the E7b discard
  hook, its kicker uses E6a's kicker table, and protection from white joins the printed
  protection mask. Extirpate's split second joins Legolas's Quick Reflexes' check. Leyline of
  Sanctity is offered from an opening hand as the first upkeep begins (Chancellor of the
  Annex's shape) and gives its controller hexproof through the E3 player targeting check.
  Engineered Explosives records the colors its cast spent (Prismatic Ending's hook) as its
  sunburst charge counters and keeps the count for the sacrificed incarnation's ability.
  Liquimetal Coating records permanents that are artifacts this turn; the effective type
  check reads it. New target filters: four-point divided damage among creatures (Pyrokinesis)
  and a creature or Vehicle you control (Perilous Snare); Stern Dismissal and Extirpate use
  S1c's and S1a's filters. Meddling Mage, Extirpate and Leyline of Sanctity are Partial.
  The Meddling Mage candidate asks for a name before committing the actual entry.
  A resumed entry checks the original operation, confirmed catalog choice, controller,
  and native entry occurrence. The named-spell restriction uses the same quote and
  payment gates for ordinary casts and resolution casts. The revised native menu names
  individual split halves and Room doors, alternate Adventure and Omen spells, and
  nonland back faces in the executable registry. It checks the selected spell name,
  including disturb. Existing authenticated numeric choices retain their original
  menu, serialization and hash. A legacy combined split name remains its literal
  combined string and matches neither cast half. Names outside the registry
  and the frozen observation paths remain outside this change. A pre-entry-owner
  save without authenticated choice evidence still requires its historical engine. Leyline has
  the same native opening path as Leyline of the Void.
  A paid physical Phyrexian Metamorph copying a visible Mage chooses its own name
  before entry. The entry keeps Metamorph's physical cast receipt, commits the Mage
  characteristics and artifact type, and restores Metamorph's printing on departure.
  Paid Reanimate uses a native pre-entry copy choice across both battlefields,
  then installs the supported face-up Mage or Wall of Blossoms form before the
  Mage name choice or the Wall's draw trigger. An unsupported legal copy
  refuses the entire prompt. The saved copy binds the actual Reanimate cast
  and entry window. The native runner authenticates its original graveyard
  target during execution. Under the public native Eternal opening profile,
  Aether Vial with four charge counters uses the same prospective copy owner.
  The native replay binds the actual paid tap, reads the original live or
  last-known charge count at resolution, and authenticates the controller's
  private hand choice. Its supported face-up donors are Mage, Wall of Blossoms, the
  printed Aether Vial and an Opalescence-animated Standstill, which needs no
  as-enters choice. A Vial copy enters with zero counters. Frozen viewers
  refuse the native profile from setup, independently of the hand or its
  choice. Dress Down suppresses the physical copy choice before entry. The
  selected paid-cast, Reanimate and Vial cases passed at `4d8cd0bb9`.
  The paid physical Show and Tell successor keeps both hand selections private
  until both players have answered. Its pre-entry copy menu uses the existing
  battlefield, excluding the other entrant, and supports Mage, Wall of Blossoms
  and Containment Priest forms. Mage names are selected before the simultaneous
  entry. Priest replacements use the common pre-entry battlefield, so a Priest
  in the same batch cannot exile the other entrant. The private checkpoint
  retains confirmed-answer integrity, and ordinary hand prompts retain their
  existing observer metadata and redaction without a second executable owner.
  Source review and formatting passed; native qualification is pending.
  Other noncast copy-entry producers remain outside this path. Copied Show
  uses the pre-entry Priest replacement of every batch (#1718) but does not support
  the new Metamorph copy path; it is not qualified by this physical-spell repair.
  Extirpate uses the shared extraction continuation to require all
  public graveyard matches, offer any subset of the hidden matches, and provide the caster
  a private look at the full searched hand and library. Native qualification of this
  repair is pending. Rule 701.23 allows fail-to-find in the hidden zones.
  [Comprehensive Rules](https://media.wizards.com/2026/downloads/MagicCompRules%2020261106.txt)
  Not in this wave: Mycosynth Lattice (mana of any color needs a payment-planner change),
  Extinguisher Battleship (station), Cityscape Leveler (unearth, Powerstone), Invasion
  Submersible (waterbend, exhaust), Summon: Bahamut (these three added in S1q), Keen-Eyed
  Curator, Outland Liberator
  (day and night; added in S1o), Fiery Confluence (choose three with repeats and per-instance targets),
  Kiora's Dismissal (strive), Eowyn (a target filter that reads the source's power) and
  Unlicensed Hearse (a single-graveyard target filter); S1o adds these two as well.
- S1c (issue #365, Vintage-only sideboard cards), built in `src/eternal_sideboard_s1c_v1.rs`
  (with a `targets` submodule) and `build_eternal_s1c_v1.rs`, linked late in the recipe
  chains (after E8a and S1d, before S1a, S1b and E9b). Bounce-all (Hurkyl's Recall, Rebuild with
  its cycling), Virtue's Ruin's destroy-all, Feed the Swarm's life loss (the destroyed
  permanent's mana value), Lithomantic Barrage's 5 damage to a white and/or blue target,
  Dark Petition's spell mastery mana and Wurmcoil Engine's two tokens (deathtouch and
  lifelink Wurms) are module leaves. Spell Snare is a mana value 2 spell target; Mystical
  Dispute's {2} reduction is `DynamicCountDef::SpellTargetsBlueSpellV1`; Snapback reuses
  the blue-card exile alternative cost; Ravenous Trap adds
  `AltCostCondition::OpponentThreeCardsToGraveyardThisTurnV1`, which counts the
  opponent's cards moved to a graveyard since the last upkeep began. New target shapes
  (`StandardTargetV1`): a creature or planeswalker with mana value N or less (Long
  Goodbye) and a creature or enchantment an opponent controls (Feed the Swarm). Light of
  Day's attack and block ban are engine hooks, Urborg extends Yavimaya's extra land type
  and mana ability to Swamps, and Sphinx of the Steel Wind adds protection from red and
  green to the color protection mask. Hullbreacher replaces an opponent's draw (except
  their first actual draw in their draw step, tracked by Bowmasters' draw ordinal) with a
  Treasure for its controller in `propose_and_commit_inner`. Argentum Masticore's upkeep trigger is
  two selections (`E3ChoiceKindV1::S1cV1`): the card to discard (or none, sacrificing
  it), then the reflexive destroy target among the opponent's nonland permanents with
  mana value at most the discarded card's; it shares Stonecoil Serpent's protection from
  multicolored and uses the Masticore creature type (stable id 260 from P2b). Not in this wave:
  Archon of Absolution and Overencumbered (attack costs and taxes have no engine path),
  Azure Beastbinder, Unable to Scream and Suspend (timed or aura-based ability removal
  with new characteristics), Apostle's Blessing (protection from artifacts), Sickening
  Shoal (X tied to an exiled card), Darksteel Angel (cannot lose the game) and Portal to
  Phyrexia (subtype grant on reanimation).
  Partial: the drawing player can choose dredge or let Hullbreacher replace the draw (616.1) on
  resumable draw programs, including the monarch's draw, both Baubles' delayed
  upkeep draws, Coveted Jewel's entry and unblocked combat draws, Paradoxical
  Outcome, Psychic Frog, Plunder the Trollshaws, Tamiyo's -7, Twinned Vision,
  The Endstone's land-play draw, Kishla Skimmer's graveyard-departure draw,
  Chandra, Chill of Compliance's emblem draw, Bonder's Ornament, and both
  selected-discard draw paths. Flame of Anor uses its original selected player
  and resolves any other mode after both draw attempts, subject to that mode's
  original target legality. Its native start binds both target contracts for
  restore. A Jace win skips the other mode. Sensei's Divining Top moves only the original
  permanent to its owner's library after its draw attempt, including when a
  replacement prevents the draw. The One Ring counts its live burden increment
  or the departed incarnation's retained burden once before its first attempt.
  Veil of Summer applies its protection after the conditional draw attempt, or
  immediately when the draw condition is false. Phyrexian Dragon Engine
  discards the hand once after its original optional choice, then checks for
  replacements using the resulting graveyard. A terminal Jace win skips
  Top's move, Veil's protection and remaining Ring or Dragon Engine attempts,
  with or without a replacement choice. The Jewel
  combat continuation binds draw progress to the original trigger and transfers
  only its original battlefield incarnation after the last attempt. Outcome
  returns its legal targets in one batch and derives draw progress from actual
  original-incarnation arrivals into the spell controller's hand. Both progress
  checks validate continuation consistency. Plunder and Twinned Vision retain
  their cast-origin conditions. Tamiyo's count uses the library size when her
  ability starts, and the hand-size effect follows the last draw attempt if
  play continues. The owned draw instructions journal their start and
  actual completed attempts when the replacement continuation runs. Restore
  checks saved progress against that native evidence.
  An affected player can also choose between Jace's empty-library win and
  Hullbreacher on fixed-count draw instructions and the covered owned draws,
  on definition-owned draws nested below the root of their program, and on
  the draws Occult Epiphany and the pay-then-draw leaf stage (#717).
  Niv-Mizzet, Visionary and Hullbreacher are in separate shipped registries.
  Their damage-draw interaction has no native qualification.
  Curie's combat trigger binds the original source and controller. It uses
  current base power for the same battlefield incarnation, or the base
  power recorded in the native departure scene if that incarnation left.
  The draw count is fixed before the first replacement attempt. Historical
  serialized `CurieDrawV1` triggers retain their old fallback behavior.
  Minsc & Boo's bound reflexive trigger uses the sacrificed Hamster's
  effective power. It resolves its actual target and damage before draw
  replacement attempts begin. An illegal target stops the whole trigger.
  Historical serialized Minsc triggers retain their existing behavior.
  Circle of Protection: Blue can choose a departed blue Minsc while its
  authenticated reflexive trigger waits on the stack. The shield binds the
  original battlefield incarnation and uses the color captured at departure.
  Echo of Eons finishes both native shuffles before drawing in turn order.
  Interrupted draws retain both native shuffle commits and each player's
  completed attempts. The kernel has no generic shuffle event, so Echo
  records its successful shuffle commits only when it owns a draw choice.
  Each player applies Riddler once at the start of their draws. The first
  player's event-time adjustment remains bound when the second player draws.
  The shuffles normally remove Dredge cards from both graveyards before any
  draw can use them. The selected Echo native cases passed at `4d8cd0bb9`.
  Forgotten Realms dungeons and Undercity retain their bottom room until no
  triggered room ability from that dungeon remains. Another venture completes
  the old dungeon before starting a new one, even while an old room waits.
  Restored snapshots that already marked completion keep their recorded result.
  Taking or keeping the initiative advances an active Forgotten Realms
  dungeon. Acererak advances an active Undercity. Their next-dungeon menus
  still follow the source's native venture instruction.
  New Eternal room triggers use the dungeon's characteristics for targeting.
  Painter's Servant can color the active dungeon. A room that outlasts its
  dungeon uses the colors recorded at removal. Frozen observation profiles
  show a bound Undercity room like a bound Forgotten Realms room, as its
  venture source's trigger with the engine's legal targets. Infoset exports
  still refuse bound Undercity rooms.
  Serra's Emissary appends Dungeon after its seven historical type choices.
  Native room abilities check that protection at target selection and
  resolution, including when the room outlasts its dungeon.
  Temple of Dumathoin and Mad Wizard's Lair bind each draw attempt to the
  native venture entry and published room ability. The Lair reveals and
  offers only cards actually drawn, and an immediate Jace win ends the
  ability before the reveal. The paid Bonder's Ornament successor binds the
  actual activation and original source, including native Metamorph copies.
  It captures eligible controllers at resolution, draws in APNAP order and
  retains each player's adjusted attempts across replacement choices. A Jace
  win ends the ability before the next player's draw. Ordinary completed
  activations retain current observations; an active owned choice requires
  a successor. At `4d8cd0bb9`, the existing Bonder/Dredge competition case passed,
  but all seven new Bonder cases stopped at a shared setup assertion before
  native advance finalized payment. The helper now advances to priority and
  verifies the paid stack row before checking tap and mana; it does not resolve
  the draws. All seven passed at `1330bc320` in the 63-pass, 8-fail packet;
  the failures were confined to Portent and the copied Show and Tell fixture.
  The physical paid Portent successor binds
  its original cast, targeted-library look/order and optional shuffle before
  scheduling the caster's draw at the next turn's upkeep. A native retarget
  while it is on the stack (Misdirection) journals an authenticated rebinding
  of the paid row, so the look follows the new target; a control change of the
  paid spell (Commandeer) still fails closed. The delayed trigger
  retains the original spell contract after source departure and the native
  APNAP publication path. Each draw attempt uses the common Started/Completed
  owner for Jace, Hullbreacher, Dredge and one Riddler adjustment, with terminal
  stop and restored progress validation. Raw or borrowed-ID scheduling cannot
  replace the completed native parent. Genuine native spell copies retain the
  historical Portent schedule and ordinary draw; their replacement ownership
  remains outside this successor. That delayed draw names the ceased copy,
  which keeps its final Stack marker and generation; a live spell still cannot
  source an ability. Arcane Denial's predecessor draw records use the same
  capture; no copied Arcane Denial fixture exists yet. Ordinary
  pending and published triggers retain their public meaning through
  authenticated original source contracts; suspended
  owned replacement choices require an observation successor. After the
  start/resume and copy-fixture repairs, all nine Portent integration tests
  passed at `e32ed55cf`, including a paid spell retargeted by Misdirection,
  restore after a replacement choice, and a native copy's ordinary delayed
  draw. [Hosted Eternal integration][s1-draw-native].
  The physical Standstill successor binds the exact finalized cast identity
  and SpellCast occurrence, original battlefield source, native trigger
  publication, and successful sacrifice marker plus source departure. The
  caster's opponent receives one owned three-card instruction, with one
  Riddler adjustment, per-attempt replacements and terminal stop. A sacrifice
  replaced by exile still qualifies; a source that departed, returned, or
  changed controller cannot be sacrificed by the old trigger. Native copied
  permanents retain the ordinary predecessor route. Every Metamorph spell
  sacrifices Standstill first, so the control copy comes from a paid Vial under
  the native Eternal opening. Generic copied triggered
  abilities have no shipped producer in this slice and are not authorized by
  a copied bound receipt. Ordinary pending and published triggers retain existing
  observations; suspended owned replacement choices require an observation
  successor. Source review verified the ordinary V5/Human compatibility repair
  and authenticated historical source projection. All seven Standstill
  integration tests passed at `e32ed55cf`, including a sacrifice replaced by
  exile, stale stacked triggers, and a Vialed Metamorph copying an animated
  Standstill. [Hosted Eternal integration][s1-draw-native].
  Accumulated Knowledge's physical paid spell now owns its two sequential
  instructions. A native paid-row receipt binds the original root; completing
  the first instruction captures the count in both graveyards for the second.
  Later dredges cannot change that captured count. Each instruction applies
  Riddler once and uses the common per-attempt replacement and terminal stop.
  Actual paid both-seat fixtures cover first-draw milling of another Knowledge,
  later milling after count capture, Jace/Hull without Dredge, ordinary V5/Human,
  restore/tamper and a genuine Chandra spell copy's predecessor route. Copies'
  replacement/count ownership remains outside this component.
  Arcane Denial's physical paid successor records the actual counter target
  and both controllers at resolution, then creates two separately ordered
  delayed instructions at the next turn's upkeep. Native Commandeer control
  and retarget endpoints extend the original payment binding. Both triggers
  retain that spell incarnation after later source movement. The target's
  controller chooses zero, one, or two draws; Denial's resolution controller
  draws one. Each nonzero instruction applies Riddler once and uses the common
  Started/Completed replacement and terminal-stop receipts. Legal uncounterable
  targets still schedule; illegal targets do not. Ordinary pending triggers,
  ordering, and the optional menu remain available in V5/Human; active owned
  replacement progress requires a successor. The Human menu labels the three
  authenticated delayed options without exporting their runtime programs.
  Actual paid both-seat fixtures cover restore, control changes, retargeting,
  APNAP, both instruction orders, source reentry, Dredge/Hull, Jace/Hull,
  and source/controller/schedule/phase/count tampering. Native Chandra copies
  retain the prior serialized schedule and ordinary draw behavior; their draw
  replacement ownership and copied bound triggers are not qualified here.
  These source additions do not promote any printing to Full. Rules basis:
  Wizards' Comprehensive Rules 603.7b/d, 603.3b and 608.2b
  (https://media.wizards.com/2026/downloads/MagicCompRules%2020260619.pdf).
  Generated draws from other Premodern leaves still need their replacement
  origins; the existing ordinary serialized delayed variant is retained.
  Quantum Riddler adjusts the whole count once for uninterrupted fixed and
  dynamic draw instructions. Named draws and top-level fixed draw instructions
  from physical spells or printed triggers retain the adjusted count across
  replacement choices using native start and completion receipts.
  Coveted Jewel's entry uses the printed fixed-root owner. Its combat trigger
  and physical Paradoxical Outcome now retain one adjusted count per
  instruction with the common start and completion receipts. Outcome checks
  the native return batch before validating the adjustment. A terminal Jace
  win stops the remaining attempts and skips Jewel's transfer. Earlier saved
  continuations keep their prior format. Both-seat paid fixtures cover
  Dredge, Hullbreacher, Jace, restore and tampering. At `e32ed55cf`, the
  paid two-seat cases passed for Jewel's Riddler-adjusted entry draw, a Jace
  win before Jewel's combat transfer, and Outcome's adjusted draw count
  through dredge and a Jace win. [Hosted Eternal integration][s1-draw-native].
  Wizards' Edge of Eternities release notes specify that Riddler
  adjusts the whole instruction before individual draw replacements
  (https://magic.wizards.com/en/news/feature/edge-of-eternities-release-notes).
  Nested or dynamic suspended draws, copies, and turn-based draws with
  replacement choices still need count ownership. The selected Flame,
  Curie and Riddler cases passed at
  `4d8cd0bb9`; those passes do not cover the remaining draw owners.
- S1d, built in `src/eternal_sideboard_s1d_v1.rs` (with a `targets` submodule and
  `statics`) and `build_eternal_s1d_v1.rs`, linked late in the recipe chains (before
  S1c, S1a, S1b and E9b): the 31 Pauper sideboard cards of the metagame snapshot. Overload
  (Vandalblast, Electrickery) is the Adventure form of the card that split cards
  use to represent the paid overload cost from hand, a normal graveyard permission, or
  Future Sight's paid library permission,
  with no targets and the printed mana value on the stack (118.9c). Circle of
  Protection: Blue offers a choice among the blue objects in the public zones and
  records a shield (source incarnation, player, turn) that the damage replacement
  pass uses up. Flagbearer (Standard Bearer, Coalition Honor Guard) constrains
  target selection when an opponent announces a spell or activated ability.
  Stonehorn Dignitary's skip is a pending flag the step machine reads as the
  combat phase would begin.
  Spreading Seas joins wave E8a's land-type setter (the enchanted land is an
  Island and loses its other land types and abilities); Navigator's Compass adds
  a land type and its mana ability until end of turn, the way Yavimaya does for
  Forests. Waterbend is an option list (tap an artifact or creature, or pay the
  rest with mana) that offers only completable branches. Martyr of Sands has one
  native activation with a private selection of any number of white cards from
  the payer's hand. Finishing reveals the selected cards, pays {1}, and
  sacrifices the source. The paid reveal count sets the life gain on resolution.
  Call Damage Control is one spell
  with up to two target cards of different types from the graveyard (artifact,
  creature, enchantment or land), each returned independently. New target shapes
  are `StandardTargetV1::S1dV1`. Rhino and Flagbearer use new stable ids 361 and 362;
  Nylea's Disciple uses Centaur's existing stable id 281 from P2c.
  Partial: Martyr of Sands passed its native paid reveal and restore fixture;
  event-history consumer qualification remains pending. Standard Bearer and Coalition Honor Guard now share bounded
  complete-assignment checks for optional target counts, including early Finish,
  restored selections and payable activations. All five optional-target native
  cases passed. Goblin Welder uses the same check
  for its two dependent slots. An artifact Flagbearer is required only if its
  controller's graveyard contains a legal second target. Shatterskull Smashing
  checks whether its announced allocation can include a Flagbearer at a payable
  X. An empty allocation can still finish, and each selected target requires
  at least one damage. Chandra, Flameshaper and the Flagbearers are in separate
  shipped registries. Wave S1o (below) classifies every target shape for the
  Flagbearer obligation, judges it on the final legal roster and marks both
  Flagbearers Full. Vandalblast and Electrickery use the existing graveyard
  permission for a paid overload and retain Retrace's land discard. A free-cast
  permission offers the ordinary spell form with its original target requirement.
  Omniscience can still cast the ordinary form for free or let its controller pay
  for overload. Bolas's Citadel offers the ordinary form with its life payment.
  If both Future Sight and Bolas's Citadel grant the library cast, the ordinary
  form can still pay life and the overloaded form pays only its mana cost.
  The paid overload retains its exact Future Sight permission in the finalized
  cast publication. The current pending cast menu has no interleaved mana
  activation action and these overload payments use the ordinary mana plan.
  The affected overload fixtures and consumers still need qualification.
  Circle of Protection: Blue now rechecks blue at damage time and matches genuine
  historical damage to the chosen source incarnation. A native Stack-to-Battlefield
  entry records the exact permanent that a chosen physical cast becomes, bound
  to its published cast identity and first committed departure; later blinks do
  not retarget its shield. A virtual permanent spell starts on the stack with
  its own object identity. Its shield follows that copy through its first
  stack-to-battlefield move to the token it becomes.
  Wave P3g records departed sources' last-known color and marks the card Full (see P3g).
  The choice menu includes blue permanents, stack spells, face-up command
  objects and supported public references from stack items and waiting effects.
  Flickerwisp and Yorion's unchanged face-up exile links remain eligible
  when their waiting return moves onto the stack. Parallax Wave and Petradon
  contribute their exact live linked exiles only once the matching return
  trigger is on the stack.
  It uses the original incarnation and retained color for authenticated departed
  damage sources. Eternal records the physical Mogg Fanatic's source immediately
  before paying its sacrifice cost, even if Circle is absent. A later color or
  zone change cannot affect that damage. Legacy unmarked Fanatic activations retain
  the earlier execution path. Frozen observations show a paid physical Fanatic
  as its ordinary activated ability. Goblin Bombardment's native activation sacrificing
  another creature uses its live source while it remains on the battlefield.
  If it leaves with that activation waiting, the actual departure captures its
  last-known color and other damage characteristics, including when Circle enters
  later. Newly paid activations carry a marker and refuse restore after departure
  if the receipt is missing. Older unmarked rows retain their earlier behavior.
  Eternal excludes the Crystal and Twinflame damage owners by catalog. When a
  physical Goblin Bombardment or a Metamorph copying it is animated and
  sacrificed as its own cost, the native payment captures the source before
  sacrifice and binds it to the actual departure and published activation. For
  Metamorph this records the copied activation separately from the physical
  printing that pays the cost. Circle can offer the original source while the
  activation waits, including after Painter leaves.
  Unrelated graveyard and exile cards are excluded. Other
  embedded effect references need explicit bindings, departed references need
  last-known color and visibility evidence, and contextual hand and library
  sources remain unsupported. An in-flight saved Circle menu with the old
  broad roster refuses restore when it differs from the legal roster, preserving
  the meaning of its original option indices. Selected paid Fanatic/Painter,
  departed Minsc, Bombardment departure and self-sacrifice/copy/restore cases
  passed at `4d8cd0bb9`. Policy observation v5 omits the shields.
  [Comprehensive Rules, 609.7 and 702.96](https://media.wizards.com/2026/downloads/MagicCompRules%2020261106.txt)

The Extirpate, Martyr and Lavinia repair batch is composed at `e8d06349e2956e3a386d10a77295ebcc928a991d`.
The pinned Rust 1.94.1/MSVC standalone generator produced catalog hash
`e19d5ece9b17ec1e` from that source; the prior capability-only hash was `a07edccb09460703`.
Generator receipt SHA-256: `3fa633076153461982c151eaf6bc225d4dd73ef8feddd0b00a2784e3b7b97249`.
The guarded native batch at `90bda0c0f` completed 24 passes and four fixture
failures. Surgical, Extirpate, Martyr and the five optional Flagbearer cases
passed. The Lavinia Bestow fixture accidentally provided an extra mana creature;
the host is now summoning sick. Two Hullbreacher fixtures now use the available
Opt, and the Niv/Hull combination is documented as absent from shipped catalogs.
Those changed fixtures await rerun. The genuine `MartyrRevealPaidV1` sample is
appended with its passing producer receipt in `data/event_history_v1/README.md`;
the three event-history consumer checks remain pending.
No capability labels or playable-deck counts are promoted by this source batch.

The successor combines pre-entry Meddling Mage choices, the native Eternal
opening window, paid overload permissions and Circle/Flagbearer source repairs.
At generator source `2dfff92a7d76c620342bf7682e0e24d4a16d4217`, the pinned
Rust 1.94.1/MSVC generator produced `0255dfef9c57f234` for the revised overload
recipe. Receipt SHA-256:
`a8df5a2a37bbfa58becd863e8e6efc8d7b562293517e8c0789957fca994f3f9c`.
The following Circle menu change does not alter the registry or recipe inputs.
Native qualification and genuine Mage/opening event samples remain pending.

## Card contract and verification

Each card follows the existing contract: `engine_capability` Full only when every
reachable branch is implemented, a typed program (no name-only behavior), and a native
rules test for every new card (not only per family), modeled on `tests/standard/*`. Every
wave also adds:

- The newly playable decks to `PLAYABLE` in `tests/eternal/eternal_catalog_v1.rs`, which
  resolves them, preflights them and plays each against the next with a ranked action
  preference and with seeded random actions (so lands, mana rocks and activated abilities
  run), checking natural terminals and transcript replay. Decks with a companion play
  with it, and the games take the companion action.
- The census output, before and after, in the PR description.

Gameplay support is engineering, not playing-strength evidence. Policy encoders, training
and Spellbench entries for eternal formats are separate work; frozen Pauper encoders keep
refusing unsupported state.

## Sideboards

Once a deck's mainboard plays, its sideboard is next. The **full 75 playable share** is the
summed share of playable decks whose sideboard is Full too. The census reports it with the
missing sideboard cards of playable decks, ranked by the summed share of the decks that list
them (`sideboard_unsupported_by_share`, with each card's deck count).

The snapshot lists a companion among the sideboard's 15 cards, as tournament decklists do:
all twelve companion decks (two Legacy Yorion lists with 80-card mainboards, ten Vintage
Lurrus lists) have 15-card sideboards that include it. The census counts the companion once,
as part of the deck. Other snapshot facts a best-of-three builder has to accept: two
sideboards have 14 cards, seven mainboards have 61 or 62, and a card can take two rows of one
zone (the counts add).

Baseline (main after E9a and E9b; S0):

| Format | Playable | Full 75 | Missing sideboard cards |
| --- | ---: | ---: | ---: |
| Pauper | 95.2% | 45.5% | 32 |
| Legacy | 90.0% | 5.9% | 69 |
| Vintage | 98.1% | 0.7% | 36 |

That is 126 distinct cards. Completing decks greedily by share per new card, 45 of them reach
81% (Pauper), 53% (Legacy) and 87% (Vintage); all 126 reach the playable shares.

Stages, one PR each (S1 is one PR per wave):

- S0: the census measure above.
- S1: sideboard cards in waves, Legacy first, with the card contract of E1 to E9.
- S2: an eternal best-of-three harness under `eternal-fixtures`: format-aware deck size
  bounds (at least 60 mainboard cards, at most 15 sideboard cards with the companion
  among them), a companion-aware game builder and a catalog best-of-three test with a
  seeded random sideboarding policy. Pauper's exact 60/15 registration and its frozen
  sideboard policy are unchanged.
- S3: an owner-private outside-the-game zone for wish effects (Burning Wish, Karn, the
  Great Creator's -2, Learn, Extrapolate the Impossible), replacing the best-of-one stubs.

S2 is `src/eternal_bo3_v1.rs`. `EternalRegisteredDeckV1` admits a deck's 75 for its format
(`EternalFormatV1`: at least 60 mainboard cards, at most 15 sideboard cards, four copies of a
nonbasic card across both zones, every card Full, a named companion in the sideboard with its
condition met). The mainboard also follows the custom-deck session's 10,000-card input limit.
Each game's configuration must hold the same 75 within the same bounds, and
game one uses the registered deck. The game builder gives the session the mainboard and the
companion only while it is still in the sideboard and the mainboard meets its condition;
otherwise it is an ordinary sideboard card that game. The rest of the sideboard is the game's
outside-the-game cards (S3). Match state is `bo3_match`'s. The custom-deck session seats its
first deck as the starting player, so a prepared game lists the starting player's deck first.
`RandomSideboardPolicyV1` exchanges up to N random sideboard cards (never the companion) for
mainboard cards before games two and three, from the registered configuration each time.
`tests/eternal/eternal_bo3_v1.rs` tracks the decks whose full 75 is Full (`PLAYABLE_75`) and
plays each against the next deck of its format in a seeded match with random actions, checking
natural terminals, replay and that sided-in cards are cast.

For the opt-in native opening window, register both decks with
`EternalRegisteredDeckV1::new_with_native_opening_v1`, then call
`EternalBestOfThreeMatchV1::start_game_with_native_opening_v1` for each game.
Drive the returned `GameState` with `engine::advance_until_decision` and `engine::step`.
It uses the ordinary shuffle and alternating deal, London mulligans, then kept-hand
choices before untap. The prepared game's seat map still identifies the starting
match player as native seat P0. Companion and outside-game setup retain their
admitted configuration. This explicit registration admits the two executable
Partial Leylines alongside Chancellor of the Annex and otherwise requires Full.
Leyline of the Void and Leyline of Sanctity require this profile whenever either
appears in a registered mainboard or sideboard. That registration rule applies
even if a later catalog wave marks them Full. Ordinary declared game construction
also refuses Full printings that require the opening owner. Catalog counts still
follow the capability marks. Unenabled historical states retain the first-upkeep
path, including the historical Chancellor route.

The targeted rules fixtures board four Voids into the frozen Legacy Mardu Energy
list against Izzet Delver, check a real pre-untap entry and cleanup discard to
exile, then replay the native game-two actions to the same natural terminal.
A separate registered game checks the first paid Lightning Bolt's legal player
targets with and without Sanctity's opening action for both seats. These fixtures
are pending native execution. The Leylines remain Partial and the tracked
`PLAYABLE_75` census is unchanged.

S3 is `src/eternal_outside_game_v1.rs`. Each player's cards outside the game (a best-of-three
game's sideboard without a companion in use) are a sorted list in the eternal module state,
set at reset from the custom-deck session's optional `outside_the_game` rows in the eternal
build with the London schema. The list is excluded from public deck identities and zone
projections. Burning Wish, Karn, the Great Creator's -2,
learn (First Day of Class) and Extrapolate the Impossible offer their eligible cards as
effect options in card id order, the decline first where the effect is optional (Karn's
exile choice is its first option and may choose nothing; learn adds "discard a card, then
draw a card" while its controller has a card in hand). Karn's exile card and learn's discard
are this module's typed resolution choices (`OutsideGameChoiceV1`), because the engine's
generic object selection and nonterminal discard must sit at a fixed position of the card's
own program, while these options are built as the effect resolves. Learn uses the normal
discard path for madness and runs the draw in the interpreter so dredge can replace it. The chosen card leaves the list and enters its
owner's hand as a new object that the opponent knows. Extrapolate's controller
picks two different names one at a time and the opponent picks between them by index. The
Limited reply includes `outside_game_options` for the chooser in effect-option order. The
opponent's Extrapolate menu lists the two revealed card definitions, and the other sideboard
cards remain private.

An explicit `outside_the_game` reset field enables the public
`outside_game_rules: "outside-the-game/v1"` capability, including when both
lists are empty. The capability persists after cards leave the lists and
through snapshot restore. Omitting the reset field preserves legacy
best-of-one snapshots and hashes. Identities and counts never appear in the
capability. Infoset exporters refuse this profile with one fixed R2 detail
before projection: their canonical allocator does not yet represent hidden
sideboards. This refusal depends on the public capability, not the remaining
private cards. An empty, absent module extension contributes no hash bytes.

Historical S1 census with the original capability labels. Each entry gives the
full 75 share and the number of missing sideboard cards. The S1b row counted 82
lists before the documented Partial cards were excluded.

| Wave | Cards | Pauper | Legacy | Vintage |
| --- | ---: | --- | --- | --- |
| Baseline | | 45.5%, 32 | 5.9%, 69 | 0.7%, 36 |
| S1d (Pauper) | 31 | 94.9%, 1 | 5.9%, 69 | 0.7%, 36 |
| S1c (Vintage) | 17 | 94.9%, 1 | 5.9%, 69 | 5.9%, 19 |
| S1a (Legacy) | 24 | 95.2%, 0 | 46.0%, 46 | 25.7%, 14 |
| S1b (Legacy) | 26 | 95.2%, 0 | 52.7%, 20 | 44.3%, 10 |

The corrected census classifies 13 S1 definitions as Partial and counts 49
full-75 lists across Pauper, Legacy, and Vintage. Their mainboards and sideboards
were measured against the original snapshots with only these capability labels
changed. This is registry coverage. The combined candidate still needs its affected
native checks before these match paths are qualified.

| Format | Playable mainboard share | Full 75 share | Non-Full sideboard cards in mainboard-playable decks |
| --- | ---: | ---: | ---: |
| Pauper | 95.2% | 64.8% | 6 |
| Legacy | 90.0% | 33.8% | 25 |
| Vintage | 98.1% | 41.9% | 12 |
| Premodern | 86.0% | 0.0% | 43 |

The Legacy Bant Control mainboard leaves the playable inventory because it
contains Lavinia. Across the three MTGGoldfish formats, 41 distinct
sideboard cards remain outside Full.

### S1e: Vintage sideboards

After S1 the census lists 12 non-Full sideboard cards among Vintage's mainboard-playable
lists. Seven of them are absent from the registry and are the only gap of eight lists (37.2%
of the field). S1e adds the five whose engine paths exist or are local, completing five lists
(24.7%): Azure Beastbinder (Jewel Shops, 16.2%), Suspend (Oath of Druids, 3.5%), Sickening
Shoal (Dredge, 3.4%), Unable to Scream (Doomsday, 1.3%) and Portal to Phyrexia (Underworld
Breach, 0.3%). The Vintage full 75 share goes from 41.9% to 66.6%, and the five lists join
`PLAYABLE_75`. The other two, Mycosynth Lattice (Raker Shops 6.6%, Sphere Shops 1.6%) and
Overencumbered (Lurrus Breach, 4.3%), need global layer effects (every permanent an artifact,
everything colorless, mana spent as any color) and an Aura that enchants a player; they are
the next wave, S1f. The remaining Vintage gaps wait on the Partial Leyline of the Void and
Hullbreacher.

S1e is built in `src/eternal_sideboard_s1e_v1.rs` (with a `targets` submodule) and
`build_eternal_s1e_v1.rs`, the new tail of the recipe chains after P3f's. Behavior follows each
card's current Oracle text and rulings, checked against its XMage source:

- Azure Beastbinder: "Vigilance. This creature can't be blocked by creatures with power 2 or
  greater. Whenever this creature attacks, up to one target artifact, creature, or
  planeswalker an opponent controls loses all abilities until your next turn. If it's a
  creature, it also has base power and toughness 2/2 until your next turn." The block
  restriction is the blocker hook, read with the blocker's current power as blockers are
  declared, so a later power increase doesn't remove a block (its 2024-07-26 ruling). The
  trigger's target is a new filter with zero or one pick. On resolution a legal target's
  battlefield incarnation is recorded with the trigger's controller and a new timestamp, and
  whether it is a creature then. The record joins the ability removal chain at that
  timestamp, so abilities gained later apply (its ruling), and a creature's record sets base
  power and toughness 2/2 in layer 7b at the same timestamp, so a later setting overwrites it
  and counters and modifications still apply (its rulings). A record ends as its controller's
  next turn begins. A planeswalker that loses its abilities keeps its loyalty but can't
  activate loyalty abilities; an artifact loses its mana and static abilities.
- Suspend: "Exile target creature and put two time counters on it. If it doesn't have suspend,
  it gains suspend." The exiled card (a token ceases to exist) gets two time counters and joins
  wave E7a's suspended cards, so its owner removes a counter at each of their upkeeps and may
  cast it without paying its mana cost when the last is removed (702.62a). No catalog creature
  has printed suspend, so the card always gains it. E7a's suspend had no creature card, so it
  lacked the haste of 702.62a ("If you cast a creature spell this way, it gains haste until you
  lose control of the spell or the permanent it becomes"); S1e records the spell its owner casts
  from that trigger and gives the permanent it becomes haste while that player controls it.
  A control change through the engine's control helper ends the record.
- Sickening Shoal: "You may exile a black card with mana value X from your hand rather than pay
  this spell's mana cost. Target creature gets -X/-X until end of turn." The alternative cost
  is the black-card exile of Contagion's without the life. Choosing the exiled card announces X
  as its mana value (601.2b), so the cast asks for no X, and the spell's mana value on the stack
  is X plus 2 (202.3e). Paid normally, X is announced and paid as usual. The -X/-X is the
  engine's until-end-of-turn pump of the target. It is an Arcane instant, the first with X:
  splice onto Arcane announces the number of spliced cards where X is announced (wave E8b), so
  Desperate Ritual, the catalog's only splice card, can't be spliced onto it. No snapshot deck
  plays both; Vintage Dredge is the only one with the Shoal.
- Unable to Scream: "Enchant creature. Enchanted creature loses all abilities and is a Toy
  artifact creature with base power and toughness 0/2 in addition to its other types. As long
  as enchanted creature is face down, it can't be turned face up." An ordinary creature Aura
  whose effects, while its abilities apply, are hooks on the exact host it is attached to: the
  artifact and creature types are added in layer 4 and the Toy subtype with them, its other
  types stay; the ability removal and the 0/2 setting use the Aura's timestamp. A face-down
  host (a manifested card) can't be turned face up while it is enchanted.
- Portal to Phyrexia: "When this artifact enters, each opponent sacrifices three creatures of
  their choice. At the beginning of your upkeep, put target creature card from a graveyard onto
  the battlefield under your control. It's a Phyrexian in addition to its other types." The
  opponent chooses three creatures they control (all of them with three or fewer), which are
  sacrificed at once through the E3 choice annihilator uses. The upkeep trigger targets a
  creature card in any graveyard, as Reanimate does, and puts it onto the battlefield with the
  Phyrexian subtype as part of the entry (611.2e), as Valkyrie's Call grants Angel.

The records are pruned as each turn begins: Beastbinder's records of the player whose turn
begins and of permanents that left the battlefield, and suspend casts whose permanents left.

### S1f: Mycosynth Lattice and Overencumbered

After S1e, two Vintage sideboard cards are the only gap of three lists (12.5% of the field):
Mycosynth Lattice (Raker Shops 6.6%, Sphere Shops 1.6%) and Overencumbered (Lurrus Breach,
4.3%). S1f adds both, with the Junk token Overencumbered creates. The Vintage full 75 share
goes from 66.6% to 79.1%, and the three lists join `PLAYABLE_75`. Mycosynth Lattice also sits
in five Legacy sideboards that have other gaps. The other Vintage gaps are Leyline of the Void,
Archon of Absolution, Hullbreacher, Darksteel Angel and Apostle's Blessing.

S1f is built in `src/eternal_sideboard_s1f_v1.rs` and `build_eternal_s1f_v1.rs`, the new tail
of the recipe chains after S1e's. Behavior follows each card's current Oracle text and
rulings, checked against its XMage source:

- Mycosynth Lattice: "All permanents are artifacts in addition to their other types. All cards
  that aren't on the battlefield, spells, and permanents are colorless. Players may spend mana
  as though it were mana of any color." While a Lattice's abilities apply:
  - Every battlefield object is an artifact in addition to its other types (layer 4), tokens
    and face-down permanents included, through `engine::object_has_type`. Spells and cards in
    other zones are not permanents, so they don't become artifacts (its 2004-12-01 ruling).
    A type-setting effect with a later timestamp than the Lattice's removes the type again
    (613.7): an Elk of Oko, Thief of Crowns, and a creature or land Aura's override (Witness
    Protection, Imprisoned in the Moon). The check of whether a Lattice applies reads only
    printed characteristics and ability removals, never an artifact type or a color. What reads
    a permanent's types through the engine follows: Karn, the Great Creator's lock then covers
    every permanent its controller's opponents control, mana abilities included; Null Rod,
    Stony Silence and Collector Ouphe cover every permanent; affinity counts every permanent
    its caster controls; artifact removal can target any permanent; Beseech the Mirror's
    bargain can sacrifice any of its caster's permanents. A sacrifice's provenance keeps no
    record of the types it left with, so in eternal builds the bargain check of a cast's
    provenance accepts any permanent card.
  - Every object in every zone is colorless (layer 5), through `engine::object_color_mask`, as
    a color-setting effect at the Lattice's timestamp. Painter's Servant's color, added with a
    later timestamp, still applies, and a later setting overwrites the Lattice's (613.7): Wild
    Mongrel's chosen color, an Elk's green and a creature Aura's colors. Color-reading costs
    follow: no card in hand is blue for Force of Will's alternative cost or black for
    Sickening Shoal's and Contagion's.
  - Each player may spend mana as though it were mana of any color, colorless mana included
    (its ruling): the mana solver lets any mana pay a colored, hybrid or Phyrexian symbol, and
    a Phyrexian symbol keeps its two-life alternative, while a printed colorless symbol still
    requires colorless mana. The permission covers every payment the solver plans: spells,
    activated abilities and mana paid while an effect resolves. It changes which mana may pay
    a symbol, not the cost, so convoke and delve keep their rules: a creature tapped for
    convoke pays for {1} or one mana of its color, and a Lattice leaves it none, and delve
    pays only generic mana. Restrictions on the mana stay (its ruling): Mishra's Workshop's
    mana still pays only for artifact spells.
- Overencumbered: "Enchant opponent. When this Aura enters, enchanted opponent creates a Clue
  token, a Food token, and a Junk token. At the beginning of combat on enchanted opponent's
  turn, that player may pay {1} for each artifact they control. If they don't, creatures can't
  attack this combat." The engine's attachments link permanents, so the enchanted player is a
  module record of the Aura's battlefield incarnation. Cast, it targets an opponent; on
  resolution, if that player is still a legal target, the Aura enters and is recorded with
  them, and otherwise it doesn't resolve. Entering any other way, it enchants its
  controller's opponent (303.4f), so Show and Tell and Replenish may put it onto the
  battlefield although they leave other Auras. A state-based action puts it into its owner's graveyard when
  the player it enchants is no longer an opponent of its controller (704.5m). The entry
  trigger's tokens are created under the control of the player it entered enchanting. The
  combat trigger is controlled by the Aura's controller and triggers as the beginning of
  combat step of the enchanted player's turn begins. On resolution that player chooses
  whether to pay {N}, N being the artifacts they then control, and is offered the payment only
  when they can make it; {0} is paid. If they don't pay, creatures can't attack this turn (the
  engine has one combat phase per turn). The ban is the module's own record, cleared as the
  next turn begins, when the records of Auras that left the battlefield are dropped too.
- Junk Token: "{T}, Sacrifice this artifact: Exile the top card of your library. You may play
  that card this turn. Activate only as a sorcery." A new artifact token with the new Junk
  subtype. Its ability is the engine's impulse draw (Questing Druid's adventure), whose
  exiled card gets an until-end-of-turn play permission, so costs and timing still apply (its
  ruling). Clue and Food tokens are the Standard registry's.

### S1g: Legacy sideboards

After S1f the census lists 24 non-Full sideboard cards among Legacy's mainboard-playable lists.
Six are Partial S1 definitions, and 18 are absent from the registry. Four of the absent
cards are the only gap of five lists (12.5% of the field): Damping Sphere (Lands 4.5%,
Sewer-Cam 2.7%, Painter 0.8%, Mono-Black Midrange 0.5%), Drop of Honey (Lands), Alpine Moon and
Ghost Vacuum (Sneak and Show, 4.0%). S1g adds the four. The Legacy full 75 share goes from 33.8%
to 46.3%, and the five lists join `PLAYABLE_75`. Damping Sphere also sits in three Legacy
sideboards that have other gaps.

S1g is built in `src/eternal_sideboard_s1g_v1.rs` and `build_eternal_s1g_v1.rs`, the new tail
of the recipe chains after S1f's. Behavior follows each card's current Oracle text and
rulings, checked against its XMage source:

- Damping Sphere: "If a land is tapped for two or more mana, it produces {C} instead of any
  other type and amount. Each spell a player casts costs {1} more to cast for each other spell
  that player has cast this turn." While a Sphere's abilities apply:
  - A land's mana ability with {T} in its cost that would add two or more mana adds one {C}
    instead. Its costs and other effects stay: Ancient Tomb still deals 2 damage to its
    controller. The replacement sits where Contamination's does. The payment planner offers
    such a land as one {C}: an assembled Urza land, and Eldrazi Temple for an Eldrazi spell.
    A manual activation adds one {C}: Ancient Tomb, City of Traitors, Gaea's Cradle with two or
    more creatures, Serra's Sanctum with two or more enchantments, and a bundle such as
    "{T}: Add {W}{U}". A land tapped for one mana is unchanged. Restricted mana keeps its
    restriction (106.6a).
  - Each spell costs {1} more for each other spell its caster has cast this turn, counted
    from the cast history whether or not the Sphere was on the battlefield (its ruling). The
    increase joins the spell tax hook (Defense Grid's). Mana value is unchanged (its ruling).
- Drop of Honey: "At the beginning of your upkeep, destroy the creature with the least power.
  It can't be regenerated. If two or more creatures are tied for least power, you choose one
  of them. When there are no creatures on the battlefield, sacrifice this enchantment."
  - The upkeep trigger doesn't target (its ruling). On resolution it finds the creatures with
    the least power. Those with indestructible are passed over while another of them can be
    destroyed, and nothing is destroyed when all of them are indestructible (its rulings). One
    is destroyed and can't be regenerated (wave P1a's record). With two or more, the trigger's
    controller chooses through the E3 resolution choice, and no player acts in between.
  - The sacrifice is a state trigger (603.8), as wave P2c's Phyrexian Devourer's is. It
    triggers while no creature is on the battlefield and not again until it leaves the stack,
    and the Drop is sacrificed on resolution even if a creature is back by then (its ruling).
- Alpine Moon: "As this enchantment enters, choose a nonbasic land card name. Lands your
  opponents control with the chosen name lose all land types and abilities, and they gain
  '{T}: Add one mana of any color.'"
  - The name is an entry choice like Pithing Needle's, recorded with the Alpine Moon's
    battlefield incarnation. The options are every nonbasic land name in the executable
    registry, front faces and land back faces, one per name in definition order. Unlike
    Pithing Needle's visible names, a land not yet seen can be named.
  - Each land an opponent of the Moon's controller controls with that name joins wave E8a's
    land-type setter at the Moon's timestamp. Its abilities are removed at that timestamp,
    and its land types are removed unless a later Blood Moon, Harbinger of the Seas or
    Spreading Seas sets them again (613.7). It has "{T}: Add one mana of any color" whatever
    the order, since that ability is gained in layer 6. Supertypes and other card types stay
    (its ruling).
- Ghost Vacuum: "{T}: Exile target card from a graveyard. {6}, {T}, Sacrifice this artifact:
  Put each creature card exiled with this artifact onto the battlefield under your control
  with a flying counter on it. Each of them is a 1/1 Spirit in addition to its other types.
  Activate only as a sorcery."
  - Each exile is recorded with the Vacuum's battlefield incarnation and the exiled card's
    incarnation. The second ability reads the records of the sacrificed incarnation on
    resolution (607.2a). Each recorded card still in exile that is a creature card enters at
    once under the ability's controller.
  - Each one that enters is recorded with a timestamp. It has base power and toughness 1/1
    in layer 7b, so counters and modifications still apply. It gains the Spirit subtype in
    layer 4 and has flying from its flying counter. The engine has no flying counter kind, so
    the counter is a module record of that incarnation, as wave P3f's -2/-1 counters are.

The records are pruned as each turn begins: Alpine Moon's names and Ghost Vacuum's exiles and
Spirits whose incarnations left the battlefield or exile, and Drop of Honey's triggered state
once its trigger left the stack.

Known gaps (S1g): no effect removes counters from the Spirits, so their flying counter is not
a counter other effects can count or remove. Drop of Honey's state trigger is checked as
triggers are collected, so creatures that all leave and return within one event batch, such
as a flicker of every creature, don't trigger it (its ruling says they do).

### S1h: Overload and extraction qualification

After S1g the largest Pauper and Legacy gaps are Partial S1 definitions. S1h qualifies four of
them and marks them Full; their rules are unchanged.

- Overload: Vandalblast is the only gap of 13 Pauper lists (18.6% of the field) and
  Electrickery of Boros Moxite (1.3%); Boros Synthesizer (0.4%) lists both.
- Extraction: Surgical Extraction is the only gap of four Legacy lists (Boros Energy 7.5%,
  Omni-Tell 1.2%, Death and Taxes 60-card 0.3%, Temur Delver 0.2%), and Beseech Storm (0.6%)
  lists it with Extirpate.

The Pauper full 75 share goes from 64.8% to 85.1% and the Legacy share from 46.3% to 56.1%.
The 20 lists join `PLAYABLE_75`, and 9 Partial S1 definitions remain.

S1d built overload as the card's paid Adventure form, and the later repair added the paid
graveyard and Future Sight permissions, Retrace's land discard, the Omniscience and Bolas's
Citadel routes, and free casts that offer only the ordinary form (see S1d above). That repair
left "the affected overload fixtures and consumers" to qualify. S1a and S1b built the
extractions, and their repair added Surgical Extraction's optional subset of the matching cards
in the owner's graveyard, hand and library, Extirpate's every public graveyard match with any
subset of the hidden ones, the caster's private look at the searched hand and library in the
JSONL reply (`surgical_search_look_v1`, `extirpate_search_look_v1`), and the refusal of an
active search by frozen infoset and search consumers (see S1a and S1b above). Their native
choice, restore, disclosure and transport checks were pending.

- Fixtures: the overload fixtures in `tests/eternal/eternal_sideboard_s1d_v1.rs` cover each
  card's overloaded effect, the paid graveyard permission with a restore, Retrace's land
  discard, a free cascade, Omniscience, Future Sight's paid library permission with a restore
  and as the only legal form, and Bolas's Citadel. The extraction fixtures in
  `tests/eternal/eternal_sideboard_s1a_v1.rs` and `tests/eternal/eternal_sideboard_s1b_v1.rs`
  cover the choice in both seats, finishing with no card or a private subset, restores, the
  nonchooser's hidden roster and the Phyrexian payment; the extractions passed in the guarded
  native batch at `90bda0c0f`. All of them run in the Eternal group, which runs every
  `eternal_integration` module. They passed on Linux in each pull request run and on hosted
  Windows in the Eternal jobs dispatched at #635's head `88262eb8` and #640's head `bd168234`.
  For these pull requests the hosted Windows Eternal job replaces the local native packet (the
  maintainer's decision), so that is their native execution.
- Copies: Chandra, Hope's Beacon is the one registry card that copies a spell other than
  itself. Its trigger copies the first instant or sorcery spell its controller casts each
  turn; Storm, Replicate, Casualty and Chain of Vapor copy only their own spell. A copy of an
  overloaded spell is overloaded too (702.96c). A new S1h test casts an overloaded Vandalblast
  and an overloaded Electrickery under Chandra and checks that each copy, with no targets,
  affects every object the overloaded text names.
- Consumers: in Eternal builds a Full card reaches the registered best-of-three match, the
  custom-deck session with its JSONL server and policy observation v5, and the census. The
  best-of-three harness plays the 20 lists' matches through that server with seeded random
  actions and random sideboarding, checking natural terminals and replay. There the four cards
  are sideboard copies, drawn too rarely to reach each branch: its first run with the 20 lists
  chose no overload form, reached Surgical Extraction's search look 7 times and Extirpate's
  none. So, as for wave P2a's statics, a red deck with both overload cards and a white-black
  deck with both extractions play each other through public sessions, in both seats with
  ranked and with seeded random actions, checking natural terminals and replay. The test
  requires an overload form chosen from the JSONL action list, an overloaded spell (cast with
  the Omen method) on the public stack and both search looks in the replies. A cast whose only
  legal form is the overload takes it with no choice, so the stack count includes those casts.
  Policy encoders, training and Spellbench entries for eternal formats stay separate work, and
  frozen encoders keep refusing unsupported state (see the card contract).

As for every cast, the pending cast menu has no interleaved mana activation, so an overload cost
is paid with the ordinary mana plan. Martyr of Sands' last pending check, the three event-history
consumers of every event kind, now runs with its sample in the workspace library group on Linux
and hosted Windows. It stayed Partial then because the one list that needs it, White Aggro, also
needed Standard Bearer; wave S1n marked Martyr Full and wave S1o qualifies Standard Bearer.

### S1i: Leyline qualification

After S1h the largest Legacy gap is Leyline of the Void, the only gap of five Legacy lists
(Eldrazi 5.0%, Death and Taxes Yorion black-white 4.0%, Hogaak Moonshadow 1.8%, Mardu Energy
0.9%, Saga Storm 0.6%) and of Vintage Blue Tempo (1.8%). S1i qualifies it and Leyline of
Sanctity, which shares its native opening path, and marks both Full; their rules are unchanged.
The Legacy full 75 share goes from 56.1% to 68.4% and the Vintage share from 79.1% to 80.9%.
The six lists join `PLAYABLE_75`, and seven Partial S1 definitions remain. Leyline of the Void
also sits in Mystic Forge Combo (with Extinguisher Battleship), Vintage Mono-White Initiative
(12.2%, with Archon of Absolution), Scam (with Apostle's Blessing) and RUG Control (with
Hullbreacher), and Leyline of Sanctity in LED Dredge (with Kiora's Dismissal).

What S1a and S1b left pending, and what covers it now:

- Fixtures: the native opening fixtures in `tests/eternal/eternal_opening_v1.rs` and
  `tests/eternal/eternal_bo3_v1/eternal_bo3_leyline_v1.rs` (the Leyline and Chancellor order
  with restores and the first spell in both seats, kept cards only and a tampered owner
  refused, no nonactor menu, the snapshot Void 75 boarded into a native game two and replayed
  to its terminal, Sanctity's first-spell player targets in both seats) and the best-of-three
  module's real London keeps run in the Eternal group. They passed on Linux in each pull
  request run and on hosted Windows in the Eternal jobs dispatched at #635's, #640's and
  #644's heads, which take the place of the native packet for these pull requests, as in S1h.
- Event sample: row 322 of `data/event_history_v1/every_kind_samples.json`, `EternalOpeningV1`,
  is a genuine native sample, and the every-kind event-history checks run with it in the
  workspace library group on Linux and hosted Windows.
- Consumers: a Leyline deck registers with the native opening profile, and the JSONL
  custom-deck session keeps refusing it (the registration rule above), so its consumers are the
  registered best-of-three match through `start_game_with_native_opening_v1` and the census.
  The best-of-three harness registers both decks of a match natively when either 75 needs the
  profile and plays those games in process with the same seeded random policy. London
  mulligans and every later decision take a random action among the policy surface's legal
  actions (`PolicySurfaceV5` and `policy_legal_action_candidates_v5`, the menu the JSONL
  session offers), and a random seat starts no new spell or ability while it controls two
  stack items. Each kept-hand choice takes a random legal opening card or finishes, and a
  trigger order too large for the action list takes the listed order. The session games'
  Ward filters exist for policy observation v5, which these games don't build. Each game is
  played twice and must reach the same natural terminal with the same action transcript and
  state hash, and sided-in casts are counted as in the session games.
- Opening window: sideboard Leylines reach an opening hand too rarely to exercise it, so, as in
  S1h, two Legacy decks with four of each Leyline in their mainboards play native games in both
  seats with seeded random actions, and the test requires each Leyline to be put onto the
  battlefield from an opening hand.

### S1j: Archon of Absolution

After S1i, Archon of Absolution is the only gap of Vintage Mono-White Initiative (12.2% of the
field), the largest single-card gain left in the three formats. S1j adds it as a Full card. The
Vintage full 75 share goes from 80.9% to 93.1%, and the list joins `PLAYABLE_75`. Its sideboard
Leyline of the Void makes its best-of-three matches native (S1i).

S1j is built in `src/eternal_sideboard_s1j_v1.rs` and `build_eternal_s1j_v1.rs`, the new tail of
the recipe chains after S1g's. Behavior follows the card's current Oracle text and rulings,
checked against its XMage source (`CantAttackYouUnlessPayAllEffect` with {1} for the player and
the planeswalkers they control):

- Archon of Absolution, {3}{W}, Creature - Archon 3/2: "Flying. Protection from white.
  Creatures can't attack you or planeswalkers you control unless their controller pays {1} for
  each of those creatures."
  - Flying is the printed keyword. Protection from white joins wave P1a's printed protection
    table, which wave E6b's checks apply to targeting, blocking, damage and attachments.
  - The last ability is a cost to attack (508.1g). In a two-player game every attacking
    creature attacks the defending player or a planeswalker they control, so a declaration
    costs {1} for each attacking creature and each Archon the defending player controls whose
    abilities apply. The active player's own Archons cost them nothing. A Phyrexian Metamorph
    copying an Archon taxes too, since a copy takes the copied definition.
  - Legality: 508.1f taps the attacking creatures before the cost is paid (508.1h and 508.1i),
    so a declaration is legal only if its cost can be paid with its attackers without
    vigilance tapped. An attacking mana creature can't pay its own tax, and a vigilant one can.
    `validate_declare_attackers` checks this with the effect-mana check (`can_pay_effect_mana`)
    on a copy of the state with those attackers tapped, so no payment is ever partial.
  - Every consumer offers only declarations that check accepts. The harness surface's attack
    menus are the subsets it accepts. The policy surface's attacker scan, which the JSONL
    session and the native best-of-three games use, offers an inclusion answer only if some
    completion of the declaration passes it, probing the smallest and the largest completion.
    A larger declaration costs more and leaves less mana, so under a cost the smallest
    completion is legal whenever any is, and the probe stays exact. The scan's exactness note
    names this shape, and a test checks the offered answers against every completion.
  - Requirements: a player is never required to pay a cost to attack (508.1d), and the card's
    2019-10-04 ruling lets a creature that attacks "if able" stay home. While the defending
    player controls an Archon whose abilities apply every attack has a cost, so goad and
    "attacks each combat if able" require nothing: `required_goaded_attackers` and
    `required_attackers` name no creature, for the declaration check and the flat action
    filter alike.
  - Payment: once the declaration commits and its attackers are tapped, the cost is paid with
    the effect-mana payment (`pay_effect_mana`, the ordinary mana plan with Treasures, as
    Overencumbered's {N}), before attack triggers are collected. It is deterministic, like the
    other automatic payments, and public through its mana events.
- Consumers: a sideboard Archon rarely reaches the battlefield, so, as in S1h, a white deck
  and a green-white deck with mana creatures, each with four Archons in its mainboard, play
  each other through public sessions, in both seats with ranked and seeded random actions,
  checking natural terminals and replay. The test requires an attack declared and paid for
  against an Archon, and an attacker scan step that offers only to leave a creature out
  because its player couldn't pay for it.
  - Design note after the first run: with Archons only in the white deck, the eight games
    had no taxed attack and two steps that offered only to leave a creature out. The green
    deck's creatures were dead by the time an Archon arrived, and a random seat often taps its
    lands for mana that empties before combat. With Archons in both decks, either player's
    attacks are taxed once the other has one, and a ranked seat, which taps lands only to cast
    spells, pays for attackers with the mana it has left.

### S1k: Meddling Mage qualification

After P3g, Meddling Mage is the only gap of Premodern Grow (2% of the field) and sits in the
sideboards of Replenish (6%, with Alter Reality), Other Control (1%, with Decree of Pain and
Overgrown Estate) and Legacy Azorius Control (0.3%, with Lavinia, Azorius Renegade). S1k
qualifies it and marks it Full; its rules are unchanged. The Premodern full 75 share goes from
78% to 80%, Grow joins `PLAYABLE_75`, and five Partial S1 definitions remain.

What S1b left pending, and what covers it now:

- Fixtures: the Mage fixtures in `tests/eternal/eternal_sideboard_s1b_v1.rs` (names in both
  seats, cascade's and Bilbo's resolution casts, split halves, Room doors and Adventure names,
  a Mage put onto the battlefield by Reanimate or Aether Vial, paid, reanimated, Aether Vial
  and Show and Tell Metamorph copies, Exhume's simultaneous names in APNAP order, a token copy,
  Dress Down and Containment Priest) run in the Eternal group. They pass on Linux in each pull
  request run and on hosted Windows in the Eternal jobs dispatched at each wave's head, most
  recently #660's `b11740d0`, which take the place of the native packet, as in S1h.
- Event sample: row 321 of `data/event_history_v1/every_kind_samples.json`,
  `MeddlingMageEntryV1`, is a genuine native sample, and the every-kind event-history checks
  run with it in the workspace library group on Linux and hosted Windows.
- Consumers: the custom-deck session stopped the card's games. Policy observation v5 refused
  every state with a pending Mage entry, a recorded Mage name or a Mage entry in the event
  history ("Meddling Mage named entry requires its consumer successor"), and the policy
  surface's legal actions refused the name menu. S1k adds that successor to Limited schema 5,
  the [public shroud contract](limited_public_shroud_v1.md) the Eternal custom-deck session
  plays under:
  - Actions: each option of the name menu, its first-letter groups and then the names in the
    chosen group, is a `choose_meddling_mage_name_v1` action with its actor, entry ordinal,
    group, option index and count, and the option's text (the letter or the printed name). It
    answers the decision with `ChooseEffectOption`. The menu is the engine's: every nonland
    name in the executable registry, with split halves, Room doors, Adventure and Omen spells
    and nonland back faces, so it shows no hidden card. The native best-of-three games of S1i
    take the same actions.
  - Observation: schema 5's policy observation lists, in `projection.meddling_mage_names`,
    each battlefield Meddling Mage whose chosen name applies (the names that stop casts), with
    its public card reference and the name, seat 0's battlefield first in public battlefield
    order. The list is absent when no name applies, so other observations keep their bytes and
    hashes. A pending entry's saved world and answers stay private: the observation never
    reads them, and a name appears once its Mage has entered. So a later chooser in a
    simultaneous batch (Exhume's two Mages) doesn't see the earlier name, a known gap of the
    observation rather than of the rules. A pending native Metamorph copy menu (Reanimate's,
    Aether Vial's or a physical Show and Tell's) shares the Mage's pre-entry checkpoint and is
    still refused: it is Phyrexian Metamorph's path, and no consumer represents it yet.
  - Every other consumer of these games still refuses them, as for shroud: schema 4 and the
    earlier observation versions, the flat policy encoders and action slices, the infoset
    export and the Spellbench bridge.
- Games: sideboard Mages are cast too rarely to reach the menu often, so, as in S1h, a
  white-blue deck with four Mages in its mainboard and a black-red deck of instants and
  creatures play each other through public sessions, in both seats with ranked and seeded
  random actions, checking natural terminals and replay. A ranked seat names the first nonland
  card of its opponent's list that the menu offers (its letter, then its name), and a random
  seat takes a random option. The test requires names chosen from the action list and a
  decision whose observation lists a name while the acting player holds that card and is
  offered no cast of it. Every session game checks that no cast is offered of a card with a
  single spell name that an observed Mage chose.

### S1l: Lavinia qualification and Triumph of Saint Katherine

After S1k, Lavinia, Azorius Renegade (Partial since S1) and Triumph of Saint Katherine (not in
the registry) are the only gaps of four Legacy lists: Beanstalk Control without Yorion (3.4% of
the field), the two Azorius Tempo lists (1.8% and 0.6%) and Jeskai Tempo (1.7%). Lavinia alone
is the gap of Cephalid Breakfast (0.8%) and Azorius Control (0.3%). S1l qualifies Lavinia and
marks her Full, and adds Triumph as a Full card. The Legacy full 75 share goes from 68.4% to
77.0%, and the six lists join `PLAYABLE_75`. Bant Control's mainboard becomes playable; its
sideboard still needs Doorkeeper Thrull. Four Partial S1 definitions remain.

Lavinia:

- Fixtures: `tests/eternal/eternal_sideboard_s1a_v1/lavinia.rs` covers, in both seats, the
  branches S1 left unqualified: announced X and its restored actions, a Bestow cast against
  the creature form, a selected split half and an overload's printed value, a Room door, free
  resolution casts before their offer (Boarding Party), a madness cast refused before its
  targets, Bilbo's paid graveyard casts, and the counter following its controller after a paid
  exchange. The Bestow fixture's correction (its host is summoning sick) is in place. With S1's
  prohibition and counter tests they run in the Eternal group, so they pass on Linux in each
  pull request run and on hosted Windows in the Eternal jobs dispatched at each wave's head,
  most recently #660's `b11740d0`, which take the place of the native packet, as in S1h.
  Lavinia has no event kind of her own: her counter is a delayed trigger, and its state (spells
  cast with no mana spent while she was in play) already serializes and hashes. No consumer
  refuses her games.
- A gap found in this review: miracle. Wave E5b pays a miracle cost as an effect payment while
  the miracle trigger resolves, then casts the card under a resolution permission without
  paying its mana cost, so the cast commits no mana and Lavinia would counter an opponent's
  Terminus or Triumph cast for its miracle cost. Mana was spent to cast it: the miracle cost is
  the spell's total cost (601.2f, 702.94a). The other casts made during a resolution (cascade,
  rebound, suspend and Boarding Party's) are free and Amped Raptor's spends energy, so Lavinia
  counters those, correctly. While an opponent's Lavinia is in play, S1l records the hand
  incarnation whose miracle cost was paid, and the resolution cast from that incarnation counts
  as having spent mana. A new fixture casts Terminus and Triumph for their miracle costs under
  an opposing Lavinia, in both seats: neither is countered, and Terminus isn't offered while
  its controller controls fewer than six lands.

Triumph of Saint Katherine is built in `src/eternal_sideboard_s1l_v1.rs` and
`build_eternal_s1l_v1.rs`, the new tail of the recipe chains after P3g's. Behavior follows the
card's current Oracle text and rulings (2022-10-07 for miracle, 2024-01-12 for the pile), checked
against its XMage source:

- Triumph of Saint Katherine, {4}{W}, Creature - Human Warrior 5/5: "Lifelink. Praesidium
  Protectiva - When this creature is put into your graveyard from the battlefield, exile it and
  the top six cards of your library in a face-down pile. If you do, shuffle that pile and put it
  back on top of your library. Miracle {1}{W}"
  - Lifelink is the printed keyword.
  - Miracle: E5b's miracle costs gain Triumph's {1}{W} beside Terminus's {W}. The reveal, the
    trigger and the cast are E5b's (702.94a); the creature spell is cast while the trigger
    resolves, so its timing is ignored, on either player's turn.
  - Praesidium Protectiva is a leaves-the-battlefield trigger (603.10a) that works from the
    graveyard, as Academy Rector's does, controlled by the player who controlled Triumph. A card
    goes to its owner's graveyard, so "your graveyard" means the owner controlled it: trigger
    collection skips the ability otherwise, and a stolen Triumph that dies doesn't trigger.
  - Resolution: per the 2024-01-12 ruling, if Triumph isn't in its owner's graveyard as the
    incarnation that died, or the library has fewer than six cards, nothing happens. Otherwise
    Triumph is exiled from the graveyard and put on top of the library, and the top seven cards
    are randomized by a new `randomize_library_top_v1`, the counterpart of
    `randomize_library_bottom_v1`: every position fact in the pile is dropped, and each deeper
    fact shifts one position with the insertion.
  - The six library cards are face down in exile only during the resolution, seen by no one,
    and return in random order with Triumph. They are randomized in place, keeping their
    objects; no registry card reacts to a card being exiled from a library. Rest in Peace or a
    Leyline of the Void exiles a dying Triumph instead, so the ability doesn't trigger.
  - Known gap: in a real game, a player who knew cards in the pile (after Brainstorm, say)
    knows they are among the top seven, in an unknown order. Library knowledge is per
    position, so the observation drops those facts.
- Consumers: Triumph's trigger on the stack, the miracle reveal and the paid cast already have
  schema 5 representations (Terminus's), and the randomization is engine state, so no consumer
  needs a successor.
- Games: as in S1h and S1k, a white-blue deck with four Lavinias and four Triumphs in its
  mainboard and a blue-black deck of free and expensive noncreature spells play each other
  through public sessions, in both seats with ranked and seeded random actions, checking natural
  terminals and replay. The test requires a Lavinia counter on the public stack, a Triumph cast
  for its miracle cost from the action list and a resolved pile. Every session game checks that
  no cast is offered of a noncreature spell whose printed mana value exceeds the acting
  player's lands while an opposing Lavinia is on the battlefield.

### S1m: Extinguisher Battleship and Fiery Confluence

After S1l, Extinguisher Battleship is the only gap of Mystic Forge Combo (3.5% of the field),
which wishes for it with Karn, the Great Creator, and Fiery Confluence is the only gap of Red
Stompy (1.0%). Neither card is in the registry. S1m adds both as Full cards. The Legacy full 75
share goes from 77.0% to 81.5%, and the two lists join `PLAYABLE_75`. Tron (1.7%) also needs
the Battleship, with Cityscape Leveler, Invasion Submersible and Summon: Bahamut (S1q).

Both cards are built in `src/eternal_sideboard_s1m_v1.rs` and `build_eternal_s1m_v1.rs`, the
new tail of the recipe chains after S1l's. Behavior follows the current Oracle text, the
comprehensive rules for station (702.184, 721) and the rulings (the Edge of Eternities release
notes for station, 2015-11-04 for Fiery Confluence), checked against the XMage sources:

- Extinguisher Battleship, {8}, Artifact - Spacecraft: "When this Spacecraft enters, destroy
  target noncreature permanent. Then this Spacecraft deals 4 damage to each creature. Station
  (Tap another creature you control: Put charge counters equal to its power on this Spacecraft.
  Station only as a sorcery. It's an artifact creature at 5+.) STATION 5+ Flying, trample 10/10"
  - Spacecraft is a new artifact type (stable id 420).
  - The entry trigger targets a noncreature permanent, a new
    `StandardTargetV1::NoncreaturePermanentV1`. The Battleship qualifies itself: it enters with
    no counters. The trigger destroys the target, then the Battleship deals 4 damage to each
    creature, from its last-known state if it has left. If the target is illegal as the trigger
    resolves, it doesn't resolve and deals no damage (608.2b, the card's ruling).
  - Station (702.184a) is an activated ability at sorcery speed. Its cost is a new
    `CostComponent::TapOtherUntappedControlledCreatureV1`: another untapped creature the
    activating player controls, whoever owns it, chosen as the existing tap-another-permanent
    costs are (`CostKind::TapPermanents`). Summoning sickness doesn't matter, since the cost
    isn't {T}. The tapped creature's paid-cost reference records its power, which the engine
    already refreshes as last-known information if that creature leaves. On resolution the
    Battleship, if it is still the incarnation that activated, gets charge counters equal to
    the creature's power then, or as it last existed on the battlefield, and none if that power
    is 0 or less (rulings). It can be activated at any number of counters (721.4).
  - Station 5+ (721.2b): on the battlefield with five or more charge counters, the Battleship
    is a creature in addition to its types, with base power and toughness 10/10, flying and
    trample; off the battlefield it has no power or toughness (721.2c). The creature type comes
    from the counters alone, so an effect that later removes its abilities in layer 6 leaves it
    a creature (613.6), and flying and trample follow the removal timestamps as granted
    keywords do: Dress Down, Azure Beastbinder and Unable to Scream remove them when their
    effects are later than the Battleship, and Oko's Elk sets its types anyway. The 10/10 is the
    lowest-priority base: every other effect in the registry that can set the Battleship's base
    power and toughness (Karn, the Great Creator's +1, the Tezzeret, Cruel Captain emblem's
    Robot, Oko, Beastbinder, Unable to Scream) starts after it entered, so that effect wins by
    timestamp (613.7), as the rulings require for Karn and the Tezzeret emblem. A Phyrexian
    Metamorph copy has the Battleship's abilities with its own counters.
  - Dress Down's "Creatures lose all abilities" reads printed creature types, so that types and
    abilities don't depend on each other. A stationed Battleship's creature type doesn't depend
    on its abilities, so Dress Down now applies to it too, and so does an animated land's or
    artifact's (Celestial Colonnade), which a resolved ability gave it.
  - Found in the fixtures: wave S1e's trigger target specs answered "no target" for every
    trigger in the tables chained after its own (S1g's, S1l's and the Battleship's). S1g's and
    S1l's triggers have no target, so only the Battleship's was affected. S1e now answers only
    for its own triggers, as S1a, S1g and S1l do, and the Battleship's trigger gets its target
    from this wave.
- Fiery Confluence, {2}{R}{R}, Sorcery: "Choose three. You may choose the same mode more than
  once. - Fiery Confluence deals 1 damage to each creature. - Fiery Confluence deals 2 damage to
  each opponent. - Destroy target artifact."
  - As for Eldrazi Confluence (E5b), the ten multisets of modes are ten modes, each offered only
    when its targets exist. Each "Destroy target artifact" chosen is one slot of a new
    `StandardTargetV1::RepeatableArtifactsV1(n)`, and a slot may name an artifact another slot
    named (700.2d).
  - The chosen modes are performed in printed order, and each damage mode chosen twice or three
    times is a separate damage event (rulings). An illegal artifact target is skipped; if every
    target is illegal, the spell doesn't resolve (608.2b).
- Consumers: the station activation, its creature choice, the entry trigger's target and
  Fiery Confluence's modes use existing schema 5 representations (activated abilities,
  `ChooseCostTargets`, triggered-ability targets, Eldrazi Confluence's modes). Charge counters
  and the Battleship's types, power, toughness and keywords are in each public card's counters
  and characteristics, so no consumer needs a successor.
- Fixtures, in both seats: both cards' printed characteristics and Full capability; the entry
  trigger (destroying a land or an artifact, 4 damage to each creature, no damage when the
  target left in response, the Battleship targeting itself); station (counters from the tapped
  creature's power on resolution, last-known power after it left, none for power 0, a summoning
  sick creature tapped, no activation without another untapped creature or at instant speed,
  nothing when the Battleship left); the 10/10 flying trample creature at five counters,
  attacking only once controlled since the turn began; Karn's +1 and the Tezzeret emblem's
  Robot keeping their base power and toughness; Dress Down removing flying and trample from a
  stationed Battleship; Fiery Confluence's mode offers, the same artifact named twice, damage
  events in printed order and the spell not resolving when every target is illegal.
- Games: a colorless deck with twelve Battleships, fast mana and creatures to station with and
  a red deck of Mountains and twelve Fiery Confluences (custom decks have no copy limit) play
  each other through public sessions, in both seats, three games of each pairing with ranked
  actions and six with seeded random actions, checking natural terminals and replay. The test
  requires a Battleship entry trigger resolving, a station activation chosen from the action
  list, a stationed Battleship that is a creature in the observation, and a Fiery Confluence
  cast with a destroy mode.
  - Found in the first deck games: with four copies of each card in longer lists, no game cast
    either card. Ranked seats spent their mana on the other spells first, `rank` never
    activates an ability and takes Fiery Confluence's first mode, which has no destroy, and
    random seats often tap their mana outside their main phases, so they rarely pay for the
    Battleship. As S1k's Mage names and S1l's miracle reveals do, the harness gives ranked
    seats an S1m option: they station a Battleship while it has fewer than five charge
    counters, and choose Fiery Confluence's first offered mode with a destroy.

## Execution

Family workers implement bounded card groups in their own worktrees; one integrator owns
cross-family repairs, CI and the wave PR. No local build runs while `host_slots` shows the
desktop claimed. Cards absent from the local XMage data (59, mostly 2026 sets) take Oracle
text from Scryfall at implementation time.

Out of scope here: cards outside the snapshot (a later Oracle-template generator can cover
vanilla and templated cards), Commander-only mechanics, and model work.

## Premodern

Premodern (#384, tracked in #460) uses the cards printed from Fourth Edition through Scourge,
minus its ban list. It joins the same `eternal-fixtures` build and registry with its own
snapshot, `data/eternal_v1/meta_snapshot_mtgtop8_premodern_20261101.json`: 24 archetypes
with 90% of mtgtop8's last-two-months field (2,283 decks), the most recent list of each.
MTGGoldfish does not track Premodern. `python/tools/premodern_meta_snapshot_v1.py`
recaptures it; mtgtop8 rounds shares to whole percents and omits archetypes under 1%.

Baseline on main (2026-11-01): 76 of the 305 distinct cards are Full and no deck is
playable. 174 mainboard cards would cover all 24 lists. The first target is 70% of the
field from 88 cards in two waves, with the same contract, catalog games and census
reporting as E1 to E9:

| Wave | Content | New cards | Result |
| --- | --- | ---: | --- |
| P0 | Snapshot, capture tool, the catalog reads both snapshots | 0 | Premodern 0% |
| P1a | Stiflenought, Sligh, RG Aggro, Goblins, Terrageddon, Mono-Black Aggro, plus the 11 cards they share with P1b (Armageddon, Disenchant, Fire // Ice, Foil, Gemstone Mine, Naturalize, Portent, Rishadan Port, Smother, Sylvan Library, Terravore) | 53 | Premodern 0% to 40% |
| P1b | Enchantress, Replenish, Oath of Druids, Landstill, Psychatog, Grow | 35 | Premodern 40% to 70% by the census; Enchantress plays through sessions once schema 5 reports shroud |
| P2a | The Rock, Mono-Black Control, BW Control, Stasis, Other Control | 31 | Premodern 70% to 79% by the census |
| P2d | White Weenie, Mono-Red Control (Beloved Chaplain, Devoted Caretaker, Glowrider, Mother of Runes, Nova Cleric, Shared Triumph, Soltari Monk, Soltari Priest, Avalanche Riders, Earthquake, Firebolt, Ghitu Encampment, Pillage, Stone Rain, Veteran Brawlers) | 15 | two decks, 2% of the field |
| P2b | Survival, Madness Threshold, and the cards Elves shares with them (17 of 19; Birchlore Rangers and Thornscape Battlemage stay out) | 17 | Survival and Madness Threshold playable (4%); Elves needs Birchlore Rangers, Thornscape Battlemage and wave P2a's Genesis and Wall of Blossoms |
| P2c | Reanimator, Full English Breakfast (20 Full cards and Partial Volrath's Shapeshifter) | 20 Full | Reanimator playable; Full English Breakfast needs owning gameplay qualification |
| Elves follow-up | Birchlore Rangers and Thornscape Battlemage | 2 | Elves mainboard integrated in #613 with both-seat public-session terminal and replay qualification |
| P3a | Sideboards of Stiflenought, Sligh, Goblins, Oath of Druids, RG Aggro, Stasis and White Weenie (Anarchy, Chill, Crimson Acolyte, Cursed Totem, Essence Flare, Overload, Pyrostatic Pillar, Sphere of Law, Tranquil Domain, True Believer, Warmth) | 11 | Premodern full 75 0% to 34% |
| P3b | Sideboards of Terrageddon, Mono-Black Aggro, Survival, The Rock and Mono-Red Control (Dystopia, Engineered Plague, Gloom, Goblin Tinkerer, Haunting Echoes, Mogg Salvage, Plaguebearer, Ray of Revelation, Xantid Swarm, Zuran Orb) | 10 | Premodern full 75 34% to 53% |
| P3c | Sideboards of Psychatog, Elves and Reanimator (Crumble, Dominate, Druid Lyrist, Ihsan's Shade, Iridescent Angel, Multani, Maro-Sorcerer, Spike Feeder, Uktabi Orangutan) | 8 | Premodern full 75 53% to 58% |
| P3d | Sideboard of Enchantress (Abeyance, Karmic Justice, Sacred Ground) | 3 | Premodern full 75 58% to 66% |
| P3e | Sideboard of Madness Threshold (Absolute Law, Kor Haven, Winter Orb) | 3 | Premodern full 75 66% to 68% |
| P3f | Sideboard of Mono-Black Control (Contagion, Lurking Skirge, Phyrexian Processor) | 3 | Premodern full 75 68% to 70% |
| P3g | Sideboards of Landstill and BW Control (Akroma's Vengeance, Arcane Laboratory, Circle of Protection: Red, Infest), and Circle of Protection: Blue's Full contract | 4 | Premodern full 75 70% to 78%; Pauper 85.1% to 91.0% |
| Volrath Full (B2) | Volrath's Shapeshifter promoted from Partial to Full under the registered ordered-graveyard owner (`docs/design/premodern_shapeshifter_alter_reality_v1.md`) | 1 promoted | Premodern 304/305 Full; playable mainboards 87.0% to 90.0% (24/24); full 75 81.0% to 84.0% (23/24) |
| P3i (C2) | Sideboard of Replenish (`Alter Reality`, Layer-3 color-word replacement + Flashback `{1}{U}`) | 1 | Premodern 305/305 Full (0 Partial, 0 Missing); playable mainboards 90.0% (24/24); full 75 84.0% to 90.0% (24/24) |

P1b is built in `src/eternal_premodern_p1b_v1.rs` (with `statics` and `targets` submodules)
and `build_eternal_p1b_v1.rs`. Opalescence makes each other non-Aura enchantment a creature
(a type override) with base power and toughness equal to its mana value, a layer 7b setting
with the timestamp recorded as it enters. Parallax Wave's fade counters, Legacy's Allure's
treasure counters and Decree of Silence's depletion counters live in module state; fading is
an upkeep trigger, Parallax Wave's exiles are recorded by its battlefield incarnation and its
leaves trigger returns the cards still in exile, so an exile that resolves after the trigger
is permanent. Legacy's Allure's target is bounded by its own counters: its live ones while it
is offered and targeted, then those recorded as it was sacrificed, kept while its ability is
on the stack. Costs paid as an ability is put on the stack (Wishclaw Talisman's hook) return
Attunement to its owner's hand and remove Parallax Wave's fade counter; the same hook queues
the Decrees' "When you cycle" triggers above the cycling ability. Decree of Justice's trigger
offers each X its controller can pay. "Whenever you cast an enchantment spell", Standstill's
"when a player casts a spell", Decree of Silence's counter and City of Brass's "becomes
tapped" are hook-queued triggers. Fact or Fiction's piles and Intuition's pick are
resolution choices made by the opponent (`E3ChoiceKindV1::P1bV1`); the caster takes a Fact or
Fiction pile by pointing at one of its cards, or at none to take an empty pile. Replenish
chooses each Aura's host among the permanents already on the battlefield, then returns every
card in one event and attaches the Auras; an Aura with no legal host stays. Sickening Dreams'
"discard X cards" announces X like replicate (at most the cards in hand), also when it is cast
without paying its mana cost, since X counts an additional cost. Frantic Search chooses its
lands before its discard; the two choices are independent, so the order is unobservable.
Solitary Confinement skips its controller's draw step and gives them shroud and damage
prevention; Sterling Grove grants shroud (the Groves are recorded as they enter, so games
without one skip the check); Tsabo's Web keeps lands with nonmana activated abilities tapped;
Aura of Silence taxes its opponents' artifact and enchantment spells. Mishra's Factory and
Treetop Village reuse the Standard manland animation, Serra's Sanctum Tolarian Academy's
yield, and Skycloud Expanse is a paid additional mana ability adding a fixed bundle.

The schema 4 public-session observation cannot represent shroud, so a session refused games
where Argothian Enchantress or Sterling Grove gave a permanent shroud. The catalog games now
run on Limited schema 5, the [public shroud contract](limited_public_shroud_v1.md), whose
policy observation reports shroud on permanents and players, and Enchantress is in `PLAYABLE`.
Schema 4 still refuses those games, and now also refuses Solitary Confinement's player shroud,
which it never represented.

Known gaps:
- Fade, treasure and depletion counters live in module state: effects that read or move
  counters generally (none in the catalog) and policy observations don't see them.
- Replenish leaves in the graveyard an Aura whose enchant rule neither `AttachmentDef` nor
  the Standard Aura entry models (Animate Dead's "enchant creature card in a graveyard").
- Casting Sickening Dreams needs another card in hand even for X = 0, since the cast checks
  accept a one-card discard as the cost's shape.
- Decree of Justice's cycling {X} is paid by the automatic mana planner (no choice of
  sources), and X is at most 20.
- Tsabo's Web checks printed abilities, the copy ability retained by Thespian's Stage
  and the Construct ability from Urza's Saga. On creature lands it also counts Viridian
  Longbow's damage ability and nonmana activated abilities granted by Agatha's Soul
  Cauldron, even when their costs cannot be paid. Spreading Seas leaves these grants
  intact. An opponent's later Alpine Moon naming the land removes them. Borrowed mana
  abilities still allow untap. The activation menu uses the same rules for Longbow
  and Cauldron. Moving a Longbow to a new host gives it a new timestamp. A separate
  Foundations test checks Fishing Pole's bait grant on an animated Soulstone
  Sanctuary because that card pool lacks the Web. Other grants are outside this check.
- Dress Down reads printed creature type, so Opalescence's enchantment creatures keep their
  abilities under it.
- Parallax Wave's leaves trigger does not check whether its abilities were active as it left.
- An Opalescence or Sterling Grove entering by a path that skips the entry-counter hook is
  recorded at the next trigger collection instead.

P2c is built in `src/eternal_premodern_p2c_v1.rs` (with `statics` and `targets` submodules) and
`build_eternal_p2c_v1.rs`, which `build.rs` asks before `build_eternal_v1` and whose runtime
tables head the `eternal_cards_v1` chains (subtype ids from 280: Saproling, Centaur). Its state
(`P2cStateV1`) is created only when one of its cards needs it. New primitives:

- Undiscovered Paradise records each tap for mana and returns to hand as its controller's untap
  step begins (a hook in the untap loop, skipped while Stasis skips the whole step, so the land
  returns in the next untap step that happens); Reflecting Pool has one ability per mana type,
  each gated by `ManaAbilityConditionDef::ControllerOtherLandCouldProduceV1` (another land, not a
  Reflecting Pool, whose current mana abilities could add the type: printed colors, restricted
  colors and gated abilities with their conditions and costs ignored, plus abilities granted by
  land type changes, moons and the like, tapped or not), plus a planner hook like the Tainted
  lands'.
- Exhume is a Show-and-Tell shaped choice (active player first, a lone creature card is taken
  without a decision, then both enter at once); Death reanimates and loses life equal to the
  card's mana value; Life animates every land its controller controls through a type override
  and a 7b base of 1/1 until the turn ends (`split_card` covers Life // Death).
- Avatar of Woe: fear as a blocker restriction, `DynamicCountDef::TenCreatureCardsInAllGraveyardsV1`
  as the {6} cost reduction, destruction that cannot be regenerated (Pillage's mechanism).
- Petradon exiles two target lands (`StandardTargetV1::TwoLandsV1`) and remembers them by its
  battlefield incarnation; its leaves trigger returns those still exiled under their owners'
  control, so an exile that resolves after Petradon left is permanent.
- Phantom Nishoba: seven entry counters (none while its abilities are removed, 614.12), damage to
  it is prevented and removes a counter (a hook after the protection check in `event.rs`; one
  counter per batch of simultaneous damage, tracked by `begin_damage_batch`/`end_damage_batch`
  around the batch replacement, and damage that can't be prevented is dealt while the counter
  still comes off), and a queued life-gain trigger for the damage it dealt (wave P1a's queue),
  neither of which applies while its abilities are removed. Palinchron's bounce
  (`P2cOpV1::ReturnSourceV1`) acts only on the live incarnation that activated it.
- Putrid Imp: threshold boost and "can't block" hooks, flying until end of turn through the
  engine's keyword effect. Hermit Druid reveals to the first basic land (library knowledge is
  public), the land to hand, the rest to the graveyard.
- Phyrexian Devourer: `CostComponent::ExileTopCardOfLibraryV1` freezes the exiled card in the
  ability's paid-cost provenance and the counters read its mana value; "power 7 or greater" is
  a state trigger queued once until that instance leaves the stack (resolved or countered, 603.8)
  and queued again while the power is still 7 or more.
- Battlefield Scrounger: `CostComponent::PutOtherCardsFromOwnGraveyardOnLibraryBottomV1` (the
  exile-from-graveyard cost's choice machinery, moving to the library bottom), a threshold
  activation gate and the once-per-turn limit.
- Krosan Reclamation: `StandardTargetV1::PlayerThenUpToTwoOfTheirGraveyardCardsV1` over wave
  P2a's shuffle; flashback {1}{G}. Karmic Guide: echo generalizes wave P2d's (`echo_cost`),
  flying, protection from black and the reanimation trigger.

Known gaps (P2c): Volrath's Shapeshifter is Partial. Its native ordered-graveyard
profile binds selected donated abilities to the original host and donor while
leaving the physical printing in the copy layer. Full English Breakfast needs
full consumer and gameplay qualification. Reanimator is playable. Phantom
Nishoba's life gain reads the creature when its trigger is collected, so a
Nishoba that has lost its abilities (Dress Down) and dies from the same damage it deals still
gains that life.

Ruling notes: Premodern plays current Oracle text, so old cards follow today's wording
(mana burn and damage on the stack do not exist). The snapshot names only legal cards,
so the catalog needs no format legality check.

P2d is built in `src/eternal_premodern_p2d_v1.rs` (with `statics` and `targets` submodules)
and `build_eternal_p2d_v1.rs`, whose tables sit between P1b's and P1a's (subtype ids from 240;
P2a takes 209 upward). New primitives:

- Shadow (Soltari Monk and Priest) joins Dauthi Voidwalker's rule in `eternal_e9b_v1`: a
  shadow creature blocks and is blocked only by shadow creatures. Printed protection from a
  color joins P1a's mask (`eternal_legacy_e9a_v1::statics::protection_mask`), and Beloved
  Chaplain's protection from creatures joins Seasoned Dungeoneer's checks (targeting by a
  creature's ability, damage from a creature, blocking by a creature).
- Mother of Runes reuses wave E9a's protection record (Sejiri Steppe) with the color chosen on
  resolution. Devoted Caretaker records protection from instant and sorcery spells until end
  of turn per permanent (`P2dStateV1::spell_protection`); it stops targeting by such a spell
  (also while the card is being cast) and damage from it.
- Shared Triumph chooses its creature type as it enters (the as-enters chain of
  `eternal_cards_v1::e3`, one option per creature type among all objects in the game) and
  boosts creatures of that type through the controlled-boost hook. Glowrider adds a generic
  cost for every noncreature spell of either player through the spell cost modifiers.
- Echo (Avalanche Riders): entering records that the creature owes echo; the controller's next
  upkeep queues one trigger (a hook, so there is no trigger on later upkeeps) that offers
  paying {3}{R} (taken from the automatic mana planner, or the creature is sacrificed if it
  cannot be paid) or sacrificing. The planner never uses an ability that deals damage to the
  player, such as a painland's colors, Barbarian Ring's {R} or Ancient Tomb's {C}{C}. If only
  such a tap makes an echo cost payable, the player is asked at once which one to use, one option
  per tap and sacrificing last, and after each tap again whether to pay. This holds for every card
  with echo. A game that an older version saved at "pay or sacrifice" on such a board is refused
  by name (`EchoQuestionNeedsDamagingTapV1`), unchanged.
- Veteran Brawlers' restrictions read untapped lands when attackers and blockers are declared.
- Pillage and Devoted Caretaker use new `StandardTargetV1` filters (an artifact or land; a
  permanent you control). Earthquake damages in one batch; Nova Cleric destroys in one batch.
  Stone Rain is the Standard destroy-land spell, Firebolt a 2-damage burn spell with flashback.
  Ghitu Encampment reuses the Standard manland animation.

Observation: shadow and printed protection are not keyword flags of the schema 4 policy
observation, but like Dauthi Voidwalker's shadow and Knight of Stromgald's protection they are
printed on the card the observation names, and every blocking and targeting choice offered is
already legal under them. Protection that Mother of Runes or Devoted Caretaker grants until end
of turn is not visible in the observation (as Sejiri Steppe's is not); no game step depends on
it, because only legal actions are offered. Representing granted protection and shadow as
public facts is a protocol change outside P2d.

Known gaps (P2d):
- Echo is recorded for a new controller when `standard_cards_v1::gain_control` moves the
  creature; other control changes (the temporary control effects) do not record it. Its cost is
  paid by the automatic mana planner without a choice of sources.
- Shared Triumph offers the creature types of the creature cards its controller owns, as Cavern
  of Souls does, so the option count reveals nothing hidden; a type no card of theirs has cannot
  be named.
- Protection from instant and sorcery spells counts a card in hand, graveyard, exile or
  library being cast as a spell, so an instant's activated ability from those zones (none in
  the catalog) would be treated as one.

P1a is built in `src/eternal_premodern_p1a_v1.rs` (with `statics` and `targets` submodules)
and `build_eternal_p1a_v1.rs`, whose tables wave P1b's fall through to. New primitives:

- Split cards (Fire // Ice): the second half is the card's Adventure form, cast from hand by
  choosing it as the spell's form, and it goes to the graveyard instead of exile. On the
  stack a half has only its own colors and mana value; elsewhere the card has both colors
  and mana value 4. Fire's divided damage is announced with its targets, two picks among
  creatures, planeswalkers and players, as Fury's is.
- Morph (Exalted Angel) reuses disguise's face-down cast for {3} without the ward; turning
  it face up for the morph cost is the special action manifests already use.
- "Exile X cards from your graveyard" (Skeletal Scrying's additional cost, Flash of
  Insight's flashback with blue cards only) reuses Nethergoyf's open-ended graveyard
  exile: the caster picks cards while one more keeps the cast payable, then X is the
  number picked. Foil's "discard an Island card and another card" is an alternative cost
  picked Island first. Skirk Prospector's mana ability sacrifices a Goblin, itself
  included, as its cost target.
- Printed protection from a color (Goblin Piledriver, Knight of Stromgald, Mystic Enforcer)
  joins Sejiri Steppe's protection mask. Funeral Charm's swampwalk, Goblin Goon's attack
  and block restrictions, Goblin Warchief's cost reduction and haste, threshold (Mystic
  Enforcer, Barbarian Ring), Terravore's characteristic-defining size, Sulfuric Vortex's
  "players gain no life" (lifelink included), Goblin Vandal's "assigns no combat damage",
  Goblin Sharpshooter's untap step and "can't be regenerated" (Incinerate for the turn,
  Smother for its own destruction) are hooks.
- Gemstone Mine's mining counters work like wave E8b's depletion counters; Powder Keg's
  fuse counters are read as its ability resolves, from the incarnation that was
  sacrificed. Rith's Grove's entry trigger returns a chosen non-Lair land or sacrifices it.
- Hook-queued triggers: Gempalm Incinerator's cycle trigger (from the cycling discard),
  damage dealt by Goblin Lackey and Hypnotic Specter and to Jackal Pup, "whenever a
  creature dies" (Goblin Sharpshooter), Ball Lightning's end step, Anurid Brushhopper's
  end-step return, Sulfuric Vortex's upkeeps, Goblin Vandal's "attacks and isn't blocked"
  (as blockers are declared) and Sylvan Library's draw step (put on the stack after the
  draw). Sylvan Library's "cards drawn this turn" are the turn's draws since its upkeep
  that are still in hand.
- Cursed Scroll names a card by first letter, then name, among every registry card name,
  and reveals a card at random from its controller's hand. Portent's controller orders
  the top three cards of the target player's library. Vision Charm's land type change
  chooses one of the 18 modeled land types, then a basic land type, and fixes the affected
  lands as it resolves (611.2c); wave E8a's land-type change applies it with Harbinger of
  the Seas and the moons, the latest timestamp winning. Its phasing is wave E5a's.

Known gaps: Ice can be cast only from hand, as an Adventure form can, so a split card cast
from another zone (a flashback grant, Yawgmoth's Will) is cast as Fire; naming effects name
the whole card ("Fire // Ice"), not one half. Morph is modeled for Exalted Angel only.
Wild Mongrel's chosen color is ordered by timestamp against Painter's Servant only; a
later color-setting effect from another wave (Oko's Elk) does not override it. Exalted
Angel's life gain trigger reads its printed ability with last-known information, so damage
an effect deals for it after it left the battlefield (Legolas's Quick Reflexes) still
triggers it. Neither interaction needs a Premodern card.

### P2a

P2a is built in `src/eternal_premodern_p2a_v1.rs` (with `statics` and `targets` submodules) and
`build_eternal_p2a_v1.rs`, which sit between E9a's tables and wave P1b's. No card needs a new
creature type. New primitives:

- Morph with an X cost (Bane of the Living) extends P1a's morph. Turning it face up pays {B}{B}
  as the special action, then its controller announces X, from 0 to the generic mana they can
  still pay, as an as-enters style choice (`entry_choice_decision`), pays it, and a
  hook-queued "turned face up" trigger gives every creature -X/-X until end of turn. With no mana
  to spare no choice is offered.
- Contamination replaces the mana a land adds: the colors a land offers, the activation and the
  payment planner all see a single {B}. The land's own ability still runs (City of Brass still
  deals damage, Gemstone Mine still loses a counter); mana already floating is unchanged.
- Stasis ("players skip their untap steps") and Forsaken City ("doesn't untap during your untap
  step") are untap-step restrictions beside Tsabo's Web; Root Maze joins Archon of Emeria's tapped
  entries. Forsaken City's upkeep trigger offers a card from hand to exile, and none declines.
- Future Sight extends Bolas's Citadel's library permissions: the top card is revealed to both
  players (each observer's knowledge is refreshed before a priority decision, as for the Citadel),
  and its controller may play a land from the top or cast any other card from the top for its mana
  cost. A controller who also has a Citadel casts through the Citadel while they can pay the life.
- Cards in a graveyard act through hook-queued triggers: Genesis at its owner's upkeep (target
  creature card announced as the trigger is put on the stack, {2}{G} paid on resolution), Nether
  Spirit (only while it is the only creature card there, checked again on resolution), Gaea's
  Blessing when it goes from a library to a graveyard, and Eternal Dragon's activated return, which
  is allowed only in its owner's upkeep. Academy Rector and Veteran Explorer use dies triggers
  that function from the graveyard and the engine's library searches to the battlefield.
- Pernicious Deed's {X} is one ability per X from 0 to 8, the largest mana value in the Premodern
  pool; the controller picks which to activate. The engine's announced X for activated abilities
  belongs to a Standard card.
- Black Vise records its chosen opponent as it enters (the one opponent of this kernel) and its
  trigger is queued as that player's upkeep begins. Gerrard's Verdict's discards are chosen by
  the target player (all of a hand of two or fewer), then the caster gains 3 life per land. Gaea's
  Blessing's targets are a player and up to three cards in that player's graveyard
  (`StandardTargetV1::PlayerThenUpToThreeOfTheirGraveyardCardsV1`). Stasis's and Contamination's
  upkeep costs are choices between the cost and a sacrifice. Krosan Tusker's "When you cycle"
  trigger is queued as the cycling cost is paid, like the Decrees'.
- Diabolic Tutor reuses Demonic Tutor's program; Wall of Blossoms, Ravenous Rats, Ravenous
  Baloth, Vindicate, Innocent Blood, Zombie Infestation, High Market, Phyrexian Tower and the Tainted
  lands use existing recipes (the Tainted lands are a Verge with "a Swamp" as both subtypes).
- Phyrexian Tower and Lazotep Quarry keep the free tap separate from each creature sacrifice.
  Mana replacements and room for the output and tap triggers depend on the battlefield after
  that sacrifice. For example, sacrificing The Wondrous Wasp can restore Damping Sphere's
  abilities, and sacrificing an animated Temporary Lockdown can return the Sphere. Tower then
  produces one {C} instead of {B}{B}. While Contamination applies, Quarry needs just one
  selector for that victim. Automatic payment never chooses a creature to sacrifice (#1333).

Known gaps:
- Pernicious Deed cannot pay an X above 8.
- Stasis and Forsaken City stop permanents untapping; other things an untap step does (phasing in,
  day and night) still happen.
- Academy Rector's search may find an Aura, which the engine puts onto the battlefield with no
  host rather than leaving it in the library (no Aura is in Other Control's list).
- The Tainted lands' second ability is an automatic payment source while a Swamp is controlled
  (the planner reads the gated colors from `statics::tainted_colors`); a Verge's is not.
- Black Vise's chosen opponent is not a choice, and its record does not follow a change of control.

P2b is built in `src/eternal_premodern_p2b_v1.rs` (with a `statics` submodule) and
`build_eternal_p2b_v1.rs`, the tail of the recipe chain that wave P1a's tables fall through to.
Its cards: Birds of Paradise, Caller of the Claw, Deranged Hermit, Gaea's Cradle, Multani's
Acolyte, Nantuko Vigilante, Survival of the Fittest, Wirewood Symbiote, Yavimaya Granger,
Masticore, Arrogant Wurm, Blastoderm, Chatter of the Squirrel, Glory, Tireless Tribe, Vintara
Snapper and Yavimaya Hollow, plus the Bear token. New primitives:

- Echo (Deranged Hermit, Multani's Acolyte, Yavimaya Granger): a permanent that enters is
  recorded, and at its controller's next upkeep the hook queues a trigger that pays the echo
  cost (the automatic mana planner pays) or sacrifices it, one option when the cost can be paid
  and a plain sacrifice when it cannot. Fading 3 (Blastoderm) keeps its own fade counters in
  module state, as P1b's Parallax Wave does.
- Gaea's Cradle is a printed mana ability whose amount is the creatures its controller
  controls (the amount Priest of Titania counts for Elves). Yavimaya Hollow regenerates its
  target with wave E7b's regeneration shield. Glory's ability activates from the graveyard and
  records protection from the chosen color for every creature its controller then controls
  (wave E9a's protection records). Masticore's upkeep is Solitary Confinement's choice with a
  sacrifice option; its regeneration is wave E7b's.
- Survival of the Fittest's cost is an ordinary one-card discard whose candidates are limited
  to creature cards where the discard is chosen, counted and checked
  (`statics::discard_cost_allows`). Wirewood Symbiote's "Return an Elf you control" is the
  existing return-a-permanent cost with a new subtype filter (`PermanentFilterDef::WithSubtypeV1`).
- Caller of the Claw counts the nontoken creatures put into each player's graveyard from the
  battlefield per turn; the hook reads each batch while the creature's last-known information
  is on record.
- Morph is now keyed by name in `statics::is_morph` and `statics::morph_cost`, so Nantuko
  Vigilante ({1}{G}) joins Exalted Angel; its turned-face-up trigger is queued from the
  `TurnedFaceUp` event. Deranged Hermit's Squirrel lord and Vintara Snapper's conditional
  shroud are P1a-chain hooks (`controlled_boost`, `granted_keywords`). Masticore is the first
  Masticore creature type (stable id 260).

The Elves follow-up adds both remaining mainboard printings. Birchlore Rangers' mana action
carries a color and two distinct untapped Elves controlled by the player. The pair is paid
together and can include Elves with summoning sickness. Its morph costs {G}, and its face-down
casting route grants no ward. Thornscape Battlemage offers independent {R} and {W} kicker
choices and preserves the two paid bits on the original spell. The red trigger deals 2 damage
to any target, and the white trigger destroys an artifact. The mainboard also uses Genesis
and Wall of Blossoms from wave P2a.

Echo ignores a change of control between entering and the upkeep. Glory's protection applies
to the creatures its controller controls as it resolves. Madness Threshold's Blastoderm and Vintara Snapper have
shroud, so its games need the public shroud representation of Limited schema 5.

### P3a: Premodern sideboards

With S1 merged, every Premodern mainboard but Full English Breakfast's is Full (87.0% of the
snapshot's 90.0%), and no full 75 is. The census lists 46 missing sideboard cards among the
playable lists. P3a adds the eleven that complete seven 75s, the largest share per card:

| Deck | Share | Missing sideboard cards |
| --- | ---: | --- |
| Stiflenought | 9% | Essence Flare |
| Sligh | 8% | Anarchy, Overload, Pyrostatic Pillar |
| Goblins | 7% | Anarchy, Overload |
| Oath of Druids | 5% | Sphere of Law, Tranquil Domain, Warmth |
| RG Aggro | 2% | Overload, Tranquil Domain |
| Stasis | 2% | Chill, Cursed Totem |
| White Weenie | 1% | Crimson Acolyte, True Believer |

The full 75 share goes from 0% to 34% of the field. The seven decks join `PLAYABLE_75` and play
the S2 best-of-three harness with random sideboarding.

P3a is built in `src/eternal_premodern_p3a_v1.rs` (with a `statics` submodule) and
`build_eternal_p3a_v1.rs`, the new tail of the recipe chain after wave P2b. Behavior follows
each card's current Oracle text, checked against its XMage source:

- Anarchy destroys all white permanents and Tranquil Domain all non-Aura enchantments, at once,
  with P1a's batch: regeneration applies and indestructible permanents stay. Anarchy reads each
  permanent's current colors (Painter's Servant, Wild Mongrel); Tranquil Domain reads current
  types and subtypes, so Opalescence's animated enchantments and Urza's Saga are destroyed.
- Overload uses the engine's single kicker decision. On resolution it destroys its target if the
  artifact's current mana value is at most 2, or at most 5 when kicked. A token or face-down
  artifact has mana value 0.
- Pyrostatic Pillar and Warmth trigger from the cast event, after costs are paid, reading the
  spell on the stack: a split half's own mana value and colors, announced X included. Copies are
  not cast. The Pillar's trigger is controlled by the Pillar's controller and deals 2 damage to
  the caster, from the Pillar, even if the spell was countered or the Pillar has left. Warmth
  triggers only for spells its controller's opponent casts.
- Chill adds {2} to the total cost of each red spell for each Chill, with the other increases:
  also when the spell is cast without paying its mana cost, and before Trinisphere. The color is
  the cast form's: a split half's or Adventure's own cost, colorless face down (Disguise and
  morph), plus Painter's Servant's color.
- Cursed Totem prohibits the activated abilities of creatures on the battlefield, mana abilities
  and the automatic payment planner included, through the gate Null Rod and Clarion Conqueror
  use. Abilities of creature cards in other zones (cycling, ninjutsu, Eternal Dragon) are
  unaffected. Animated lands and Opalescence's enchantments are creatures while animated. Granted
  abilities that skipped that gate (Katilda's mana, Rain of Filth's sacrifice) now check it.
- Crimson Acolyte has printed protection from red, and its {W} ability gives any target creature
  protection from red until end of turn, as one of wave E9a's protection records.
- True Believer gives its controller shroud. Player shroud is now Solitary Confinement's or True
  Believer's; only Solitary Confinement still prevents damage and skips the draw. Limited schema
  5's public shroud reports the player, and schema 4 consumers refuse the game as before.
- Sphere of Law prevents 2 of each damage event from a red source to its controller, for each
  Sphere, unless damage can't be prevented. It applies first, before Twinflame Tyrant's and Ojer
  Axonil's increases, redirection and every shield, so damage it absorbs spends no shield. The
  source's color is the damage event's (a captured departure's color when one is recorded).
- Essence Flare is an enchant creature Aura with +2/+0. As the enchanted creature's controller's
  upkeep begins, the Aura's controller's trigger is queued with that creature bound, and it puts
  a -0/-1 counter on the creature if it is still on the battlefield, through the counter
  placement that applies Doubling Season.

Known gaps:
- The affected player does not choose the order of Sphere of Law and other replacement effects
  (616.1). Sphere first is the best order except against Ojer Axonil's increase of damage above 2.
- Sphere of Law reads an ordinary departed source's color in its current zone, as every
  color-based prevention here does: a dead Wild Mongrel's chosen color is gone.

### P3b: Premodern sideboards

After P3a the census lists 35 missing sideboard cards among the playable lists. P3b adds ten
that complete five more 75s:

| Deck | Share | Missing sideboard cards |
| --- | ---: | --- |
| Terrageddon | 8% | Ray of Revelation, Zuran Orb |
| Mono-Black Aggro | 6% | Dystopia, Engineered Plague, Gloom, Plaguebearer |
| Survival | 2% | Goblin Tinkerer, Xantid Swarm, Zuran Orb |
| The Rock | 2% | Engineered Plague, Haunting Echoes, Plaguebearer |
| Mono-Red Control | 1% | Mogg Salvage, Zuran Orb |

The full 75 share goes from 34% to 53% of the field, and the five decks join `PLAYABLE_75`.
The other sideboards wait on harder cards: Enchantress and Landstill on Sacred Ground's and
Karmic Justice's cause tracking, Circle of Protection: Red and Meddling Mage on the Full contract
of their S1 siblings, Psychatog on Dominate's target bounded by the announced X.

P3b is built in `src/eternal_premodern_p3b_v1.rs` (with `statics` and `targets` submodules)
and `build_eternal_p3b_v1.rs`, the new tail of the recipe chains: P3a's tables fall through to
it, and so do wave P2b's flashback, alternative cost, keyword and triggered ability tables.
Behavior follows each card's current Oracle text, checked against its XMage source:

- Zuran Orb's "Sacrifice a land: You gain 2 life." is an ordinary activated ability with the
  controlled-permanent sacrifice cost (Ravenous Baloth's, with a land filter).
- Ray of Revelation destroys target enchantment, with flashback {G}.
- Mogg Salvage destroys target artifact. Its free cast is an alternative cost with a new
  condition, an opponent controlling an Island and its caster a Mountain, by current subtypes as
  for Massacre. Cost increases still apply to the free cast.
- Goblin Tinkerer's "{R}, {T}: Destroy target artifact. That artifact deals damage equal to its
  mana value to this creature." reads the mana value before the destruction. The artifact deals
  the damage whether or not it was destroyed (indestructible, regenerated), from its last known
  object, and only while the Tinkerer is still on the battlefield.
- Xantid Swarm has flying. Its attack trigger bans the defending player's spells for the turn
  through Orim's Chant's record (wave E9a).
- Gloom adds {3} to white spells and to activated abilities of white enchantments. The
  engine checks the source's current colors and types. The tax also applies to abilities
  with no printed mana cost, including Seal of Cleansing's sacrifice and a mana ability
  borrowed through Agatha's Soul Cauldron (#1339). Forensic Gadgeteer can reduce the
  activation cost of an artifact to a minimum of one mana.
- When Painter's Servant makes Urza's Saga white, Gloom taxes its chapter I tap. The player
  must activate that tap explicitly and pay from other sources. Automatic payment skips
  the taxed source. The engine checks room for the resulting mana and tap triggers after
  payment, including when Contamination replaces the land's output (#1382).
- Gloom also taxes the sacrifice ability that Rain of Filth grants a white enchantment
  land. The player pays before sacrificing it, which can free space for the black mana.
  A tapped land can still pay the sacrifice cost. Wild Growth gives no bonus because the
  ability does not tap the land (#1383).
- Engineered Plague's as-enters choice offers every creature type of the closed subtype pool,
  with case twins once, in a fixed order, so the choice reveals nothing hidden and can name the
  opponent's types. All creatures of the chosen type get -1/-1, beside Shared Triumph's boost
  (layer 7c).
- Plaguebearer's "{X}{X}{B}" is one ability for each X from 0 to 8, as Pernicious Deed's X is,
  each targeting a nonblack creature with mana value exactly X. The target is checked again on
  resolution, so a morph turned face up in response makes the ability fizzle.
- Dystopia's cumulative upkeep is an upkeep trigger of its controller: an age counter (kept in
  module state by battlefield incarnation, like fade counters), then pay 1 life for each age
  counter or sacrifice it. The choice is offered only when the life can be paid (119.4). Its
  other trigger is a printed trigger at the beginning of each upkeep, controlled by Dystopia's
  controller. "That player" is a branch on a new condition, whether it is the trigger
  controller's turn: its controller on their own turn and the opponent otherwise. That player
  sacrifices a permanent that is green or white now, through the engine's sacrifice choice with
  a new color filter, which authenticates the choice against the trigger's printed program.
- Haunting Echoes exiles target player's graveyard except basic land cards as one batch, then
  every card in that player's library with the name of a card exiled this way, then that player
  shuffles.

The best-of-three run with the new decks found a fault from wave E5b: a replicated Consign to
Memory halted at its copy's target choice. The interpreter offers that choice with the resolving
replicate trigger off the stack, and the public boundary shows the trigger again, so the check of
the pending choice saw the trigger as a new candidate. The check now recomputes the choice in the
interpreter's view, so the copy is offered and checked against the same targets.

Known gaps:
- Haunting Echoes exiles every matching library card; the searching player can't choose to
  find fewer (701.19b). Finding fewer never helps its caster in the snapshot decks.
- Plaguebearer's X stops at 8, Pernicious Deed's bound (the largest mana value in the Premodern
  pool).
- Xantid Swarm's ban, like Orim's Chant's, is checked where casts are offered from hand and by
  madness, not for casts granted while a spell resolves.

### P3c: Premodern sideboards

After P3b the census lists 25 missing sideboard cards among the playable lists. P3c adds eight
that complete three more 75s:

| Deck | Share | Missing sideboard cards |
| --- | ---: | --- |
| Psychatog | 3% | Dominate |
| Elves | 1% | Druid Lyrist, Spike Feeder, Uktabi Orangutan |
| Reanimator | 1% | Crumble, Ihsan's Shade, Iridescent Angel, Multani, Maro-Sorcerer |

The full 75 share goes from 53% to 58% of the field, and the three decks join `PLAYABLE_75`.
The other sideboards wait on harder cards: Enchantress, Landstill and BW Control on Sacred
Ground's and Karmic Justice's cause tracking and on Circle of Protection: Red, Replenish on
Alter Reality's text change, Grow and Other Control on Meddling Mage's Full contract, Madness
Threshold on Winter Orb's untap choice, and Mono-Black Control on Contagion's -2/-1 counters,
Lurking Skirge's type change and Phyrexian Processor's life payment.

P3c is built in `src/eternal_premodern_p3c_v1.rs` (with a `statics` submodule) and
`build_eternal_p3c_v1.rs`, the new tail of the recipe chains after P3b's. Spike Feeder brings
the Spike creature type (stable id 380). Behavior follows each card's current Oracle text and
rulings:

- Dominate's "Gain control of target creature with mana value X or less." uses Blue Sun's
  Twilight's targeting: the kernel announces X after targets, so a creature is a legal target
  when some payable X reaches its mana value, and X is then at least that mana value. The pairs
  of X and target are the ones 601.2b and 601.2c allow. The target is checked again on
  resolution, and the control change has no duration.
- Crumble destroys target artifact, which can't be regenerated, and that artifact's controller
  gains life equal to its mana value, both read before the destruction. The life is gained also
  when the artifact survives (indestructible), and not when the target is illegal.
- Ihsan's Shade has printed protection from white, and Iridescent Angel flying and protection
  from all colors (each of the five), through wave E6b's protection checks.
- Multani, Maro-Sorcerer has shroud. Its power and toughness are each the number of cards in
  all players' hands, a characteristic-defining ability in every zone, so a Multani cast with
  no other card in either hand dies as a 0/0.
- Druid Lyrist's "{G}, {T}, Sacrifice this creature: Destroy target enchantment." is an
  ordinary activated ability.
- Spike Feeder enters with two +1/+1 counters, as Triskelion does. "{2}, Remove a +1/+1
  counter from Spike Feeder: Put a +1/+1 counter on target creature." and "Remove a +1/+1
  counter from Spike Feeder: You gain 2 life." use the +1/+1 counter removal cost.
- Uktabi Orangutan's "When Uktabi Orangutan enters, destroy target artifact." is an enters
  trigger with a mandatory artifact target, its controller's own artifacts included.

### P3d: Premodern sideboards

After P3c the census lists 17 missing sideboard cards among the playable lists. P3d adds the
three that complete Enchantress (8% of the field): Abeyance, Karmic Justice and Sacred Ground.
The full 75 share goes from 58% to 66%, and Enchantress joins `PLAYABLE_75`. Landstill and BW
Control also need Sacred Ground but still wait on Circle of Protection: Red.

P3d is built in `src/eternal_premodern_p3d_v1.rs` and `build_eternal_p3d_v1.rs`, the new tail
of the recipe chains after P3c's. Behavior follows each card's current Oracle text and rulings:

- Abeyance: "Until end of turn, target player can't cast instant or sorcery spells, and that
  player can't activate abilities that aren't mana abilities. Draw a card." records the player
  for the turn. The cast check is the selected-form hook Lavinia and Meddling Mage use, so the
  cast form's types decide (an Adventure's instant is barred, its creature is not), for
  ordinary casts and for casts made while a spell resolves. The activation check is split
  second's, so special actions stay legal, and mana abilities are never barred. Spells already
  on the stack are unaffected.
- Karmic Justice and Sacred Ground read which player's spell or ability made a permanent leave
  the battlefield. While a spell or ability resolves, the engine keeps its controller in a
  runtime scope that is never serialized or hashed, set where effects run (synchronous and
  resumable); state-based actions, costs paid on activation and mana abilities run outside it.
  The zone-change choke point (`event::materialize_event_v1`) hands each battlefield-to-graveyard
  move inside the scope to this module, which reads the permanent before it moves and queues the
  triggers in wave P1a's queue. The watching permanents are the Karmic Justices and Sacred
  Grounds on the battlefield. A batch of simultaneous moves reads them and its departing
  permanents as it begins, so one that leaves in the same batch still sees the others
  (603.10a).
- Sacred Ground: "Whenever a spell or ability an opponent controls causes a land to be put
  into your graveyard from the battlefield, return that card to the battlefield." Destruction
  and sacrifice both count, and so does a land its owner no longer controlled. The trigger
  returns the exact card that went to the graveyard, so a token or a card that has since left
  the graveyard stays where it is.
- Karmic Justice: "Whenever a spell or ability an opponent controls destroys a noncreature
  permanent you control, you may destroy target permanent that opponent controls." A move is a
  destruction unless the engine's sacrifice marker precedes it, so sacrifices don't trigger it
  (its 2023-09-01 ruling), and a Karmic Justice destroyed by an opponent's spell or ability
  triggers for itself. The target is any permanent the opponent controls; whether to destroy
  it is chosen on resolution.

Known gaps (P3d): an effect that puts a permanent into a graveyard without destroying or
sacrificing it counts as a destruction for Karmic Justice. Effect mana paid during a resolution
(Treasures) is inside the scope, but those are sacrifices of nonland tokens, which neither card
counts.

### P3e: Premodern sideboards

After P3d the census lists 14 missing sideboard cards among the playable lists. P3e adds the
three that complete Madness Threshold (2% of the field): Absolute Law, Kor Haven and Winter Orb.
The full 75 share goes from 66% to 68%, and Madness Threshold joins `PLAYABLE_75`.

P3e is built in `src/eternal_premodern_p3e_v1.rs` and `build_eternal_p3e_v1.rs`, the new tail
of the recipe chains after P3d's. Behavior follows each card's current Oracle text and rulings:

- Absolute Law: "All creatures have protection from red." Every creature on the battlefield,
  whoever controls it, has protection from red while an Absolute Law's abilities apply (its
  2004-10-04 ruling), and a permanent has it only while it is a creature. The color joins the
  protection mask that wave E6b's checks apply to targeting, blocking, damage and attachments.
- Kor Haven is a legendary land with "{T}: Add {C}." and "{1}{W}, {T}: Prevent all combat
  damage that would be dealt by target attacking creature this turn." The ability records the
  creature's battlefield incarnation for the turn, and wave E6a's fog check prevents that
  creature's combat damage. Unlike Maze of Ith's, the prevention is one way: damage dealt to
  the creature is not prevented.
- Winter Orb: "As long as Winter Orb is untapped, players can't untap more than one land
  during their untap steps." The untap step reads whether an untapped Winter Orb applies before
  anything untaps, so an Orb that is tapped as the step begins lets every land untap (its
  2016-06-08 ruling). While one applies, the lands that would untap are held back and the
  active player chooses one of them to untap, through the as-enters choice chain that the
  engine answers before it leaves a step without priority (the draw-step dredge choice uses it
  too). A single held land untaps without a choice. Untapping isn't optional, so there is no
  option to untap none. Lands that wouldn't untap anyway (Stasis, a skip marker, an attachment)
  are not options, a chosen land with a stun counter loses the counter instead, and other
  permanents untap as usual.

### P3f: Premodern sideboards

After P3e the census lists 11 missing sideboard cards among the playable lists. P3f adds the
three that complete Mono-Black Control (2% of the field): Contagion, Lurking Skirge and
Phyrexian Processor. The full 75 share goes from 68% to 70%, and Mono-Black Control joins
`PLAYABLE_75`. The remaining sideboards wait on the Full contracts of S1's Partial siblings,
Circle of Protection: Red for Landstill and BW Control and Meddling Mage for Grow, Replenish
and Other Control, and Replenish also on Alter Reality's text change.

P3f is built in `src/eternal_premodern_p3f_v1.rs` (with a `targets` submodule) and
`build_eternal_p3f_v1.rs`, the new tail of the recipe chains after P3e's. Behavior follows each
card's current Oracle text and rulings, checked against its XMage source:

- Contagion: "You may pay 1 life and exile a black card from your hand rather than pay this
  spell's mana cost. Distribute two -2/-1 counters among one or two target creatures." The
  alternative cost is Force of Will's, with black for blue. The counters are divided as the
  spell is announced (601.2d), like Pyrokinesis's damage: a new target filter takes two picks
  among creatures, and a creature picked twice is one target with both counters. On resolution
  each target that is still legal gets its counters. -2/-1 counters are their own kind, so they
  neither annihilate with +1/+1 counters (704.5q) nor count as -1/-1 counters for persist. They
  live in module state per battlefield incarnation, as Dystopia's age counters do, and change
  power and toughness in layer 7c through the controlled boost hook.
- Lurking Skirge: "When a creature is put into an opponent's graveyard from the battlefield, if
  this permanent is an enchantment, it becomes a 3/2 Phyrexian Imp creature with flying." The
  trigger reads each battlefield-to-graveyard move of a permanent that left as a creature,
  tokens included, as Goblin Sharpshooter's does. For each such move it queues one trigger in
  wave P1a's queue for every Lurking Skirge whose abilities apply, that is an enchantment, and
  whose controller is an opponent of the creature's owner (whose graveyard it went to). On
  resolution the Skirge must be the same battlefield incarnation and still an enchantment
  (603.4). The change has no duration. The Skirge becomes a creature and stops being an
  enchantment (205.1a; XMage retains no type), a Phyrexian Imp with base power and toughness
  3/2 in layer 7b at the effect's timestamp, with flying, and stays black. The type change
  joins the Oko's Elk overrides, so Opalescence stops animating it, and an ability removal with
  a later timestamp (an Elk, Dress Down) takes the flying away. A Skirge that becomes a
  creature can attack only if its controller has controlled it continuously since their most
  recent turn began (its 2008-08-01 ruling), which the engine's summoning sickness already
  tracks for every permanent.
- Phyrexian Processor: "As this artifact enters, pay any amount of life. {4}, {T}: Create an
  X/X black Phyrexian Minion creature token, where X is the life paid as this artifact
  entered." The payment is an as-enters choice in Engineered Plague's shape. The controller of
  a Processor that has just entered, by any route, chooses an amount from 0 to their life total
  (119.4; paying 0 is allowed, its 2004-10-04 ruling) and pays it as life loss. The amount is
  recorded for that battlefield incarnation. The ability reads the record of the incarnation
  that activated it, so it still knows X if the Processor leaves in response. The token is a
  new registry token, Phyrexian Minion Token (a black Phyrexian Minion creature), whose power
  and toughness are the recorded X, as for Skyclave Apparition's Illusions. Minion is a new
  creature type, appended with stable id 381 in Eternal builds only.

The records are pruned as each turn begins, when the stack is empty: the counters, changes and
Minion sizes of permanents that left the battlefield, and the payments of Processors that left it.

Known gaps (P3f): a Lurking Skirge that leaves the battlefield with the creature (603.10a) has
no trigger; it would resolve with no effect. Cards outside the eternal decks that count every
counter kind (Innkeeper's Talent, Warden of the Inner Sky) read only the core counters, as for
Dystopia's age counters.

### P3g: Circles of Protection

After P3f the census lists 8 missing sideboard cards among the playable Premodern lists. P3g adds
the four that complete Landstill (6% of the field) and BW Control (2%): Akroma's Vengeance,
Arcane Laboratory, Circle of Protection: Red and Infest. Circle of Protection: Red is wave S1d's
Circle of Protection: Blue with red, and Blue's Partial gap is Red's too, so P3g closes it for
both and marks Circle of Protection: Blue Full. Blue is the only gap of Pauper Tron (5.9% of the
Pauper field). The Premodern full 75 share goes from 70% to 78% and the Pauper share from 85.1%
to 91.0%. Landstill, BW Control and Pauper Tron join `PLAYABLE_75`, and four Premodern sideboard
cards stay missing: Meddling Mage, Alter Reality, Decree of Pain and Overgrown Estate.

P3g is built in `src/eternal_premodern_p3g_v1.rs` and `build_eternal_p3g_v1.rs`, the new tail
of the recipe chains after S1j's. The Circle changes live in S1d's module. Behavior follows each
card's current Oracle text, checked against its XMage source, and rules 113.7a, 400.7b, 609.7
and 616.1:

- Circle of Protection: Red, {1}{W}, Enchantment: "{1}: The next time a red source of your
  choice would deal damage to you this turn, prevent that damage." S1d's source menu, shield and
  damage-time color check (609.7b) take the color as a parameter. Blue keeps its serialized
  leaves and shields. Red's leaves carry their color, and a shield records its color only when
  it isn't blue, so existing states keep their hashes.
- Departed sources, for both Circles. A player may choose an object an ability on the stack
  refers to even after it has left its zone (609.7a), and an ability whose source has left uses
  the source's last-known information (113.7a). S1d offers such a source only with an
  authenticated capture (Mogg Fanatic's and Goblin Bombardment's paid sacrifices, a waiting
  Minsc), and the shield compares damage with the live object. So a Seal of Fire or Siege-Gang
  Commander sacrificed to its own ability, a channeled Twinshot Sniper, or a Grim Lavamancer
  killed in response can't be chosen while its ability waits, and its damage, dealt from its new
  incarnation, escapes a shield chosen while it was on the battlefield. P3g closes this:
  - Record: while a Circle of Protection is on the battlefield or a shield exists, a permanent
    that leaves the battlefield, and a card that leaves a hand for a graveyard or exile, records
    its incarnation and color as they are just before the move, in S1d's state, if it is blue or
    red, since no Circle can choose a source of neither color. The records are dropped as each
    turn begins, when no ability can still wait on one and every shield has expired, and an
    empty list adds nothing to a state's JSON or hash.
  - Menu: the source of an activated or triggered ability on the stack whose source has left
    the battlefield or hand its contract names is offered, by that incarnation, when a record
    gives it the Circle's color and its card is now in a public zone (a graveyard, exile face up,
    the battlefield, the stack or the command zone).
  - Prevention: wave P3d's runtime scope of the resolving spell or ability, never serialized or
    hashed, now also keeps the resolving ability's source contract. While it resolves, damage
    from that source after the source has left is damage from the contract's incarnation, with
    the recorded color, so a shield chosen before or after the source left prevents it.
  - The authenticated captures of Mogg Fanatic, Goblin Bombardment and Minsc take precedence.
  - Not offered, with no effect on what can be prevented: other objects that stack objects or
    waiting effects refer to beyond S1d's list, cards in hands and libraries, and a departed
    source whose card went to a hand or library. Such an object can deal damage this turn only
    as a new object, after it is cast or enters the battlefield (400.7), which no shield
    follows, or as the source of its own ability, which the menu offers. A shield chosen while a
    bounced source was on the battlefield still prevents its waiting ability's damage. No
    registry card copies a permanent spell (S1h's copy audit), so the 400.7b binding needs only
    cast spells.
- Arcane Laboratory, {2}{U}, Enchantment: "Each player can't cast more than one spell each
  turn." It joins Archon of Emeria's limit (`eternal_vintage_v1::cast_prohibited`): a player who
  has cast a spell this turn, before the Laboratory entered or not, can't cast another while one
  applies. Copies aren't cast, so they don't count. The limit gates casts from priority (every
  cast method, flashback included) and madness offers. No Premodern card casts a spell while
  another resolves, so that route, which Archon's limit doesn't gate, isn't reachable from a
  Laboratory.
- Infest, {1}{B}{B}, Sorcery: "All creatures get -2/-2 until end of turn." Drown in Sorrow's
  boost without its scry.
- Akroma's Vengeance, {4}{W}{W}, Sorcery: "Destroy all artifacts, creatures, and enchantments.
  Cycling {3}". Its destruction is Nevinyrral's Disk's (wave P2a): one simultaneous destruction
  of every artifact, creature and enchantment on the battlefield, to which regeneration shields
  apply and which indestructible permanents survive. Cycling is wave E6a's cycling ability.
- Consumers: a sideboard Circle rarely reaches the battlefield with a red source to choose, so,
  as in S1j, a white deck with Circles of Protection: Red in its mainboard and a red deck with
  Seal of Fire play each other through public sessions, in both seats with ranked and seeded
  random actions, checking natural terminals and replay, and the test requires a Circle shield
  chosen through the public action list.

Known gaps (P3g): a Circle that arrives while a departed source's ability waits, with no Circle
or shield present when that source left, can't choose it; only an enchantment put onto the
battlefield during that window (Academy Rector's dies trigger) could. When two shields would
prevent the same damage, the protected player doesn't choose which is used up (616.1); that
matters only if the source's colors change later in the turn.

### P3h: Other Control and Full English Breakfast sideboards

After P3g and Meddling Mage (#661), the Premodern census has two missing sideboard cards in
Other Control (1% of the field: Overgrown Estate and Decree of Pain), four missing sideboard
cards in Full English Breakfast (3%: Enlightened Tutor, Auramancer, Monk Realist and Ghitu
Slinger), and Alter Reality in Replenish (6%). Wave P3h adds the six cards of Other Control and
Full English Breakfast as Full. Premodern Other Control joins `PLAYABLE_75`, raising the
Premodern full 75 share from 80.0% to 81.0% (and reducing missing cards across the Premodern
snapshot from 8 to 2: Alter Reality, which needs layer-3 color-word replacement, and Volrath's
Shapeshifter, which remains Partial in the Full English Breakfast mainboard).

P3h is built in `src/eternal_premodern_p3h_v1.rs`, `src/eternal_premodern_p3h_v1/targets.rs` and
`build_eternal_p3h_v1.rs`, the new tail of the recipe and trigger chains after S1m's. Behavior
follows each card's current Oracle text, checked against XMage and rules 113.7a, 608.2b, 701.8,
701.19, 702.29 and 702.30:

- Overgrown Estate, {W}{B}{G}, Enchantment: "Sacrifice a land: You gain 3 life." An activated
  ability on the battlefield whose cost sacrifices a controlled land (`PermanentFilterRecipe::Land`)
  and whose resolution gains 3 life.
- Decree of Pain, {6}{B}{B}, Sorcery: "Destroy all creatures. They can't be regenerated. Draw a
  card for each creature destroyed this way. Cycling {3}{B}{B}. When you cycle this card, all
  creatures get -2/-2 until end of turn."
  - Spell (`P3hOpV1::DecreeOfPainV1`): collects every non-indestructible creature on the
    battlefield, commits one simultaneous zone-change batch to the graveyard (bypassing
    regeneration shields, as Wrath of God does), and counts how many of those incarnations left
    the battlefield (701.8). Creature tokens and creatures exiled instead by a replacement effect
    (Rest in Peace, Leyline of the Void, Dauthi Voidwalker) were still destroyed and count;
    indestructible creatures and noncreature permanents survive and don't. In ordered-graveyard
    games (`graveyard_order_v1`), if two or more creatures enter a graveyard together, the draw
    waits until the owner orders that batch. The leaf runs in the resumable interpreter and stages
    its draws as a `DrawCards` frame after the batch commits, so a Dredge creature destroyed by
    Decree of Pain itself can dredge the spell's draws.
  - Cycling: `Cycling {3}{B}{B}` from hand, and wave P1b's `activation_paid` queues
    `decree_of_pain_cycled()` (Infest's `-2/-2` boost) whenever the paid cost moved the card out
    of its owner's hand (702.29c, including when Dauthi Voidwalker exiles the discarded card).
    Because the trigger goes on top of the cycling ability, `-2/-2` resolves before the cycling
    draw.
- Enlightened Tutor, {W}, Instant: "Search your library for an artifact or enchantment card,
  reveal it, then shuffle and put that card on top." Uses `EffectOp::SearchLibraryCardsToDestination`
  with the new `LibraryCardFilter::ArtifactOrEnchantmentCardV1` (fingerprint 65) and
  `LibrarySearchDestinationV1::LibraryTopAfterShuffle` (revealing any found card and allowing
  fail-to-find per 701.19b).
- Auramancer, {2}{W}, Creature - Human Wizard 2/2: "When this creature enters, you may return
  target enchantment card from your graveyard to your hand." Entry trigger targeting the new
  `StandardTargetV1::EnchantmentCardInOwnGraveyardV1` with a two-option `Choice` (`MoveAllTargets`
  to hand or no-op); if the targeted card leaves the graveyard before resolution, the trigger
  fails to resolve (608.2b) without offering the choice.
- Monk Realist, {1}{W}, Creature - Human Monk Cleric 1/1: "When this creature enters, destroy
  target enchantment." Mandatory entry trigger targeting `TargetSpec::EnchantmentPermanent`.
- Ghitu Slinger, {2}{R}, Creature - Human Nomad 2/2: "Echo {2}{R}. When this creature enters, it
  deals 2 damage to any target." Joins wave P2d's `echo_cost` (`{2}{R}`, including control-change
  tracking and departed-source echo-cost last-known information) and has a mandatory entry trigger
  targeting `TargetSpec::AnyTarget` (`EffectOp::DealDamage` for 2, preserving departed-source
  color for Circle of Protection: Red).
- Consumers: `tests/eternal/eternal_premodern_p3h_v1.rs` covers all six cards in both seats
  (including ordered-graveyard batches, Dredge on a creature Decree of Pain destroyed, exile
  replacements, departed-source Circle of Protection: Red prevention and Echo LKI), and plays two
  40-card decks built around the P3h cards through public schema-5 sessions in both seats under
  ranked and seeded random policies with replay checks.

### Volrath's Shapeshifter Full (Step B2, #460)

See `docs/design/premodern_shapeshifter_alter_reality_v1.md` for the complete Layer-3 donor contract,
typed refusal (`UnsupportedMechanic::FullTextDonorOutsideSetV1`), registered Premodern
ordered-graveyard owner (`mtg-kernel-premodern-ordered-registered/v1`), and schema-5 preflight
refusal (`DeckPreflightError::RequiresOrderedGraveyardOwnerV1`). Following steps A1 (#768), A2
(#793), and B1 (#927), step B2 flips `Volrath's Shapeshifter` from `partial` to `full` in
`data/eternal_v1/cards_v1.json`, adds `premodern-full-english-breakfast` to `PLAYABLE` and
`PLAYABLE_75` (routed through the in-process ordered driver), and updates the Premodern census on
`data/eternal_v1/meta_snapshot_mtgtop8_premodern_20261101.json` to **304 of 305 distinct cards
Full** (0 Partial, 1 Missing: `Alter Reality`), **90.0% of 90.0% playable mainboards** (24/24),
and **84.0% full 75s** (23/24).

### P3i: Alter Reality Full (Step C2, #460)

Wave P3i (`src/eternal_premodern_p3i_v1.rs`, `build_eternal_p3i_v1.rs`,
`tests/eternal/eternal_premodern_p3i_v1.rs`) adds `Alter Reality` (`{1}{U}`, Instant, Flashback
`{1}{U}`) on top of Step C1's Layer-3 color-word infrastructure (`src/text_color_change_v1.rs`) and
appended `StandardTargetV1::SpellOrPermanentV1`. Oracle text was cross-checked against XMage at
`a5c90fe180021e70e2a644ade00eeab07f857a40` (`Utils/mtg-cards-data.txt:25485`;
`Mage.Sets/src/mage/sets/Torment.java:195` notes `AlterReality.java` is unimplemented there, so
the registry row uses `"java_file": null`). On resolution (CR 608.2), the controller picks the old
color word (`From`, 5 options in WUBRG order) and replacement word (`To`, 4 remaining options in
WUBRG order) via `EffectOptionChoicePurpose::ChooseTextColorWordV1` and
`ActionSemanticV1::ChooseTextColorWordV1`, then applies the change after the 305-card+9-token
Premodern audit (halting with `UnsupportedMechanic::TextColorChangeOutsideAuditV1` on unaudited
face-up targets). With `premodern-replenish` joining `PLAYABLE_75` (138 decks) and the CR 613.8
Volrath's Shapeshifter x Alter Reality interaction verified in both seats, the Premodern snapshot
census reaches **305 of 305 distinct cards Full** (0 Partial, 0 Missing), **90.0% of 90.0%
playable mainboards** (24/24), and **90.0% full 75s** (24/24).

### S1n: Vintage Scam, Legacy Bant Control, Jeskai Control and LED Dredge sideboards

Wave S1n closes four single-card sideboard gaps across Vintage and Legacy, adds Vintage Paradoxical
Outcome's Darksteel Angel, and promotes Pauper's Martyr of Sands from Partial to Full:

- `vintage-scam` (1.0% of the Vintage snapshot) completes its 75 with Apostle's Blessing, raising
  Vintage Full 75 share from 93.1% to 94.1% (and adding Apostle's Blessing to Pauper Infect and
  Kiln Fiend).
- `legacy-bant-control` (0.1%), `legacy-jeskai-control` (1.2%) and `legacy-led-dredge` (1.0%)
  complete their 75s with Doorkeeper Thrull, From the Ashes and Kiora's Dismissal, raising Legacy
  Full 75 share from 81.5% to 83.8% (`PLAYABLE_75` grows from 120 to 124 decks).
- `vintage-paradoxical-outcome` (3.4%) gets Darksteel Angel as Full, leaving only Hullbreacher
  (Partial) outside Full in its 75.
- `Martyr of Sands` (2.0% of Pauper sideboards) is promoted from Partial to Full in
  `data/eternal_v1/cards_v1.json` (raising Pauper Full cards from 390 to 392) now that wave S1h's
  `MartyrRevealPaidV1` event-history checks and S1n's public-session consumer game cover its hand
  reveal and sacrifice cost end to end.

S1n is built in `src/eternal_sideboard_s1n_v1.rs`, `src/eternal_sideboard_s1n_v1/targets.rs` and
`build_eternal_s1n_v1.rs`, the new tail of the eternal recipe chains after P3h, and adds
`Subtype::Thrull = 440` (`CreatureTypeV60::Thrull`) to the creature-type roster. Behavior follows
each card's current Oracle text, checked against XMage and rules 101.4, 601.2b-c, 608.2b, 614.16,
701.8, 701.19, 702.16 and 704.5m-n:

- Apostle's Blessing, {1}{W/P}, Instant: "Target artifact or creature you control gains protection
  from artifacts or from the color of your choice until end of turn." Cast cost uses `{1}` plus
  `CostComponent::Phyrexian(ManaColor::W)` (paying `{W}` or 2 life when at least 2 life is
  available), targeting `StandardTargetV1::ControlledArtifactOrCreatureV1`. Resolution offers six
  `Choice` branches (`S1nProtectionV1::Artifacts` or `Color(W|U|B|R|G)`) after target revalidation
  and records a turn-scoped `BlessingV1` on the target's battlefield incarnation. Color grants join
  `eternal_legacy_e9a_v1::statics::protection_mask`; artifact protection joins
  `eternal_e5a_v1::statics::object_protected_from` / `protects_from_departed_types`, departed
  ability-source target legality in `engine::legal_targets_unrestricted_v1`, historical source-type
  damage prevention in `fixed_source_damage_v3`, Aura/Equipment unattachment SBA in
  `eternal_pauper_e6b_v1::protection_removes_attachment` (704.5m-n), and returning-Aura host
  filtering in `effect::returning_aura_hosts_in_zone` and Replenish.
- Doorkeeper Thrull, {1}{W}, Creature - Thrull 1/2: "Flash, flying. Artifacts and creatures
  entering don't cause abilities to trigger." Joins `eternal_vintage_e7b_v1::statics::entry_triggers_suppressed`
  alongside Karn, Argent Defender (plus S1f's Overencumbered entry trigger), suppressing triggered
  abilities caused by artifacts or creatures entering (including simultaneous entry with the Thrull
  itself and token creation, 603.6d / 614.16a) while leaving non-artifact non-creature permanent
  entry triggers and as-enters replacement effects untouched.
- Darksteel Angel, {9}, Artifact Creature - Angel 4/4: "Flying, indestructible. You can't lose the
  game and your opponents can't win the game. Creatures you control can't have -1/-1 counters put
  on them." While controlled on the battlefield with printed abilities active, joins
  `game_outcome_protection_v1::cannot_lose` (which `cannot_win` and `eternal_cards_v1::e3::win_game`
  also consult) without enabling FDN's `game_outcome_protection_v1` CardDef surface, and blocks
  `-1/-1` counter placement on creatures its controller controls across
  `EffectOp::AddMinusOneMinusOneCounter`, `standard_creatures_v1`'s counter-transfer placement and
  Moonshadow's entry counters (`ReplacementInputV48::entry_prevents_minus1_minus1_v1`).
- From the Ashes, {3}{R}, Sorcery: "Destroy all nonbasic lands. For each land destroyed this way,
  its controller may search their library for a basic land card and put it onto the battlefield.
  Then each player who searched their library this way shuffles." `S1nOpV1::FromTheAshesV1`
  simultaneously destroys every non-indestructible nonbasic land (checking effective `Supertype::Basic`
  so Blood Moon lands remain nonbasic, and honoring regeneration shields per 701.8), counts lands
  whose battlefield incarnations actually departed per controller, and in APNAP order (101.4)
  stages a two-option `Choice` per affected player between searching up to `k` basic land cards
  onto the battlefield untapped (shuffling iff they chose to search, even on fail-to-find) and
  declining without shuffling.
- Kiora's Dismissal, {U}, Instant: "Strive - This spell costs {U} more to cast for each target
  beyond the first. Return any number of target enchantments to their owners' hands." Targets
  `StandardTargetV1::AnyNumberEnchantmentsV1` (`0..=64`), adds `targets.len() - 1` `{U}` strive
  costs in `spell_costs_v1::selected_spell_mana_costs_v1` (preserving strive surcharges under
  Omniscience's free base cast), filters unpayable extra target picks and Flagbearer obligations in
  `engine::kioras_dismissal_cast_targets`, and simultaneously returns each still-legal target
  enchantment on resolution (`S1nOpV1::KiorasDismissalV1`, 608.2b).
- Consumers: `tests/eternal/eternal_sideboard_s1n_v1.rs` covers all five S1n cards and Martyr of
  Sands in both seats, and plays two 40-card decks built around all six cards through public
  schema-5 sessions in both seats under ranked and seeded random policies with replay checks.

### S1o: Flagbearer qualification and Legacy sideboards

Wave S1o has two parts: the Pauper Flagbearers qualified to Full (first), and four new Legacy
sideboard cards (second). Together they add eight lists to `PLAYABLE_75` (124 to 132).

#### Flagbearer qualification

After S1n the only non-Full sideboard cards of Pauper's mainboard-playable lists are Standard
Bearer (White Aggro 2.0%, Mono-White Aggro 1.1%, Boros Bully 0.2%, Azorius Faeries 0.1%) and
Coalition Honor Guard (Snacker Gates 0.8%), both registered Partial by S1d. S1o qualifies them
and marks both Full. The Pauper full 75 share goes from 91.0% to 95.2%, the Pauper playable
share, and the five lists join `PLAYABLE_75`. This part leaves Legacy (83.8%) and Vintage (94.1%)
unchanged.

Both cards share the current Oracle text "While an opponent is choosing targets as part of
casting a spell they control or activating an ability they control, that player must choose at
least one Flagbearer on the battlefield if able." The published rulings (2016-06-08) say that
any player's Flagbearer may be targeted, that triggered abilities need not target one, and that
changed targets and copies with new targets need not either. Rule 601.2b chooses modes before
targets and 601.2c announces the number of targets before choosing them, so the caster is never
forced into a mode or a count that allows a Flagbearer, and the obligation is about the whole
announced set: one Flagbearer among the targets satisfies it.

What S1d left: the general legal-target path kept only Flagbearers on the last target slot of a
pending cast or activation, which is sound only when every slot draws from one roster. A
read of the code found four reachable escapes, each now a failing-then-passing rules test:
Collective Brutality escalated to shrink and drain (the last slot is an opponent, so the
creature slot was never restricted), Searing Blaze (choosing a player without a Flagbearer
emptied the creature slot's obligation), Pest Infestation's wide optional roster (restricted
only at its 64th slot, so it could always finish early), and per-card cast filters, which ran
after the restriction (Dominate with an Honor Guard above the payable X offered no target at
all).

New pieces:

- `eternal_sideboard_s1d_v1::flagbearer` classifies every target spec by how its slots relate:
  one slot, one shared roster (picks only exclude themselves; the count may be capped by cost or
  life), divided allocations (one point per pick, repeats allowed), independent slots (a fixed
  count of rosters that earlier picks do not change), dependent slots (at most three slots whose
  rosters differ or depend on earlier picks), a leading permanent slot (only the first slot can
  name a permanent), and no permanent slot. The classification is an exhaustive match over
  `TargetSpec`, `StandardTargetV1` and each wave's filter enum (S1d, C1a, C1b, C1c, C2c, C4a,
  C4c, S1o) with no wildcard arm, so a new target shape does not compile until it is classified;
  a library test checks the classes against the slot counts of every printed spell form, kicked
  form and activated ability, and of the specs built from mode choices (Collective Brutality's
  masks, Mystic and Eldrazi Confluence, Fiery Confluence, the C2c lands).
- Each class has a rule: the exact complete-assignment search (the S1d search, now for every
  shape with at most two slots and for dependent slots), the shared-roster rule (a pick that is
  not a Flagbearer stays only while a Flagbearer can still follow it, and finishing is refused
  when the last slot could have taken one), the independent-slot rule (a slot must take a
  Flagbearer when no later slot can), and the leading-slot rule.
- The obligation moved out of `legal_targets_for_controller_from_source` into
  `engine::cast_target_choices` and `engine::activation_target_choices`, after Pest Infestation's
  payable-X filter, the X-bounded creature filter (Blue Sun's Twilight, Dominate) and the
  payability checks. Shatterskull Smashing and Kiora's Dismissal keep their payable-allocation
  and strive completions. Pest Infestation's filter now reads the length of the prefix being
  extended instead of the pending cast's targets, so a completion search judges it correctly. The
  pending-cast validation checks each target against the bound menu while the caster is still
  choosing and refuses a complete selection that could have named a Flagbearer.
- Triggered abilities, spell copies and changed targets never used these two functions; with the
  general-path restriction gone they are free in every case, as the rulings say.

Guard: every shared path above runs its Flagbearer rule only when
`statics::flagbearer_requirement_applies` holds for the chooser (an opponent controls a Standard
Bearer or Coalition Honor Guard with its abilities active), and only in `eternal-fixtures`
builds. Otherwise each returns exactly what it returned before: the removed general-path
restriction was a no-op without that condition. The default Pauper, FDN and Standard builds
compile the new module and the new Pest Infestation filter signature but run none of it: the
module is reached only from `eternal-fixtures` code, and Pest Infestation is not in their
registries.

Limits: the shared-roster and independent-slot rules assume what their class says; a card filter
or cost that depended on which object was picked (rather than how many) would need the exact
search. The exact search is bounded to three slots. Hullbreacher stays Partial (issue 717).

Verification: `tests/eternal/eternal_sideboard_s1o_flagbearers_v1.rs` plays each escape and each
ruling in both seats (Collective Brutality's shrink and drain and all three modes, Searing Blaze,
Pest Infestation with an artifact Standard Bearer at X 1 and X 2, Dominate's filter, Journey to
Nowhere's trigger, Grapeshot's storm copy, Misdirection's new target, a mode that avoids
targeting, Agony Warp's two slots, either player's Flagbearer, Mogg Fanatic's activation and a
Bearer without its ability under Dress Down, a Phyrexian Metamorph copy of a Bearer as the
binding object and the target, Mystic Confluence's three bounces and Fire Covenant's last payable
pick), and a white Flagbearer deck plays a red burn deck
through public schema-5 sessions in both seats under ranked and seeded random policies with
replay checks. The S1d Flagbearer fixtures run unchanged.

#### Legacy Rakdos Reanimator, Naya Initiative and Dimir Control sideboards

The second part adds four Legacy sideboard cards, each the only gap of its list's 75 except Outland
Liberator:

- `legacy-rakdos-reanimator` (2.2% of the Legacy snapshot) completes its 75 with Stronghold Gambit,
  `legacy-naya-initiative` (0.9%) with Eowyn, Fearless Knight and `legacy-dimir-control` (0.3%) with
  Unlicensed Hearse, raising the Legacy full 75 share from 83.8% to 87.2% (three more `PLAYABLE_75`
  lists).
- `legacy-selesnya-depths` (1.2%) gets Outland Liberator as Full; its 75 still needs Keen-Eyed
  Curator, which the Vintage Cube waves (#710) deliver, so the list stays out of `PLAYABLE_75`.

S1o is built in `src/eternal_sideboard_s1o_v1.rs`, `src/eternal_sideboard_s1o_v1/targets.rs` and
`build_eternal_s1o_v1.rs`, linked after S1n and before C1a in the recipe and trigger chains (the
transform-face tables reach it from the tail of E9a's). Behavior follows each card's current
Oracle text and rulings (Scryfall, read 2026-11-17) and rules 101.4, 113.7a, 302.6, 603.3d,
604.3, 607.2a, 608.2b, 611.2c, 614.12, 702.16, 702.122 and 702.145:

- Stronghold Gambit, {1}{R}, Sorcery: "Each player chooses a card in their hand. Then each player
  reveals their chosen card. The owner of each creature card revealed this way with the lowest
  mana value puts it onto the battlefield." `S1oOpV1::StrongholdGambitV1` offers each player with a
  card in hand, in APNAP order, one resolution choice (`E3ChoiceKindV1::S1oV1(GambitV1)`, exactly
  one card of their own hand, private to the chooser; the earlier pick is carried in the choice but
  is not in the later chooser's menu). After both picks every chosen card is revealed, and the
  creature cards among them with the lowest printed mana value (all of them on a tie) are put onto
  the battlefield under their owners' control in one batch; the rest stay in hand. As with Show
  and Tell's paid route, the destinations are decided from the battlefield before any entrant
  moves, so Containment Priest exiles an entrant only if it was already on the battlefield, not
  when it enters in the same batch. The entrants sent to the battlefield are
  recorded in the wave's state (`S1oStateV1::gambit_entries`, absent from snapshots and hashes
  while empty) and `eternal_sideboard_s1a_v1::statics::replace_zone_change` leaves them alone. The
  record stays while an entrant waits in hand for an as-enters choice (Meddling Mage's name) and
  is dropped once the entrants have moved. After the reveal, the owner of a Phyrexian Metamorph
  among the entrants chooses what it copies, in APNAP order. Only then are the destinations
  decided (616.1c, 614.12), so a Priest already on the battlefield exiles the Metamorph unless it
  would enter as an artifact that isn't a creature. With nothing to copy it enters as itself.
  As Mox Diamond, it costs its owner a land only if it enters, so the discard comes after the
  destinations.
- Eowyn, Fearless Knight, {2}{R}{W}, Legendary Creature - Human Knight 3/4 (the snapshot and the
  registry spell the name without the accent): "Haste. When Eowyn enters, exile target creature an
  opponent controls with greater power. Legendary creatures you control gain protection from each
  of that creature's colors until end of turn." The trigger targets with
  `StandardTargetV1::S1oV1(OpponentCreatureGreaterPowerV1)`, which compares with the source
  incarnation's current power, or its last-known power once it left (the shared creature stats
  cache); the pending-trigger check keeps the source for it, as for the source-power graveyard
  filter. On resolution the target is checked again (608.2b); its colors are read before it is
  exiled (the ruling: its colors as it last existed on the battlefield) and every legendary
  creature its controller controls at that moment gets one wave E9a protection record per color
  until end of turn (611.2c), so a legendary creature that arrives later is not protected.
- Unlicensed Hearse, {2}, Artifact - Vehicle */*: "{T}: Exile up to two target cards from a single
  graveyard. Unlicensed Hearse's power and toughness are each equal to the number of cards exiled
  with it. Crew 2" (the note's "Crew 1" was wrong). The {T} ability targets with
  `StandardTargetV1::S1oV1(UpToTwoCardsFromOneGraveyardV1)` (zero to two physical graveyard cards;
  the first fixes the owner), exiles the still-legal targets at once and links each card that
  reached exile to the Hearse incarnation (`S1oStateV1::hearse_exiles`). The power and toughness
  are a characteristic-defining ability read in `eternal_cards_v1::characteristic_defining_power`:
  the linked cards still in exile, and 0 off the battlefield or for a new object after a blink.
  A crewed Hearse with nothing exiled with it is 0/0 and dies (the card's ruling). Crew is Reckoner
  Bankbuster's; the {T} ability works the turn the Hearse arrived while it is not a creature, and
  not while it is a crewed creature that came under its controller's control this turn.
- Outland Liberator, {1}{G}, Creature - Human Werewolf 2/2, back face Frenzied Trapbreaker,
  Creature - Werewolf 3/3: "{1}, Sacrifice this creature: Destroy target artifact or enchantment.
  Daybound" and the same ability, "Whenever this creature attacks, destroy target artifact or
  enchantment defending player controls. Nightbound" on the back. The name joins
  `standard_keywords_v1::is_daybound`, so the day and night of Brutal Cathar and Graveyard
  Trespasser (726, 702.145) turn it, make it day when it is the first daybound permanent and let
  it enter as Frenzied Trapbreaker at night. The sacrifice ability is Cathar Commando's recipe and
  works on both faces; the attack trigger exists on face 1 only and targets
  `TargetSpec::OpponentArtifactOrEnchantmentPermanent`.

Limits:

- A copy of the Stronghold Gambit spell can't ask what a Phyrexian Metamorph copies, because the
  saved answer names the paid cast. If there is something to copy, the engine halts that game
  (`InvalidEffectContinuation`) before revealing. Choosing a face-down creature halts the game as
  on the other noncast routes. No Legacy list in the snapshot plays Metamorph.
- The day or night designation is not a field of the policy observations; the face is (as for
  Brutal Cathar in Standard sessions).
- `legacy-selesnya-depths` waits for Keen-Eyed Curator (#710).

Verification: `tests/eternal/eternal_sideboard_s1o_v1.rs` covers every printed branch above in
both seats (lower, equal and greater power, a power change and Eowyn leaving before resolution,
two graveyards, zero targets, the 0/0 crewed Hearse, blink, both faces, night and day turns,
casting at night, the front face attacking without a trigger, Priest in and before the batch,
Priest and Meddling Mage entering together in either order, a noncreature pick, an empty hand,
Metamorph with nothing to copy and its copy choice beside another entrant, a second Metamorph, a
Priest, Mox Diamond and Meddling Mage, a Metamorph copy of the Hearse counting its own exiled
cards, protection from exactly the exiled colors and none for a colorless creature, and the
second chooser's menu and policy observation not depending on the first pick, with the chosen
cards public after the reveal) and plays a red-white deck with Eowyn and Gambit against a green
deck with Liberator and Hearse through public schema-5 sessions in both seats under ranked and
seeded random policies with replay checks. `tests/eternal/eternal_bo3_v1.rs` plays the three
completed lists in seeded best-of-three matches with random sideboarding.

### S1q: Legacy Tron sideboard

After S1o, `legacy-tron` (1.7% of the Legacy snapshot) is the only Legacy list whose 75 misses
three cards: Cityscape Leveler, Invasion Submersible and Summon: Bahamut (two copies). None of
them was in the registry. S1q adds the three as Full cards and the Powerstone token as a Full
token row. The Legacy full 75 share goes from 87.2% to 88.9% (`legacy-tron` joins
`PLAYABLE_75`); the only missing sideboard card of a playable Legacy list is now Keen-Eyed
Curator (`legacy-selesnya-depths`).

S1q is built in `src/eternal_sideboard_s1q_v1.rs`, `src/eternal_sideboard_s1q_v1/targets.rs`
and `build_eternal_s1q_v1.rs`, linked after S1o and before C1a in the recipe and trigger
chains; the mana-ability table is reached from the tail of P2b's and the Saga table from the
tail of the Vintage table's. Behavior follows each card's current Oracle text and rulings
(Scryfall, read 2026-11-17) and the Comprehensive Rules of 2026-11-06: 400.7, 601.2f to 601.2h,
602.2, 608.2b, 701.67 (waterbend), 702.84 (unearth), 702.177 (exhaust), 704.5s and 715 (Sagas,
715.1a for a Saga that is also a creature):

- Cityscape Leveler, {8}, Artifact Creature - Construct 8/8: "Trample. When you cast this
  spell and whenever this creature attacks, destroy up to one target nonland permanent. Its
  controller creates a tapped Powerstone token. Unearth {8}". The cast trigger functions on
  the stack (`TriggerCondition::CastSelf`, Ugin, Eye of the Storms' shape) and the attack
  trigger is ordinary; both target with `StandardTargetV1::S1qV1(UpToOneNonlandPermanentV1)`
  (any player's nonland permanent, the attacking Leveler included). On resolution the target
  is checked again, its controller is read, it is destroyed, and that player creates one
  Powerstone token tapped, also when the target survived (indestructible or regenerated), as
  Stroke of Midnight's token does. No target, or an illegal one, does nothing. Unearth is
  Phyrexian Dragon Engine's recipe (a graveyard ability at sorcery speed, haste, the
  leave-the-battlefield exile and the next end step's exile); unearthing is not casting, so
  only the attack trigger follows it (the card's ruling).
- Powerstone token, Artifact - Powerstone: "{T}: Add {C}. This mana can't be spent to cast a
  nonartifact spell." Its mana ability is a definition (`ManaAbilityDef`, tap for one), as
  The Mightstone and Weakstone's is, so the automatic spell planner never taps it, and
  `restrict_produced_mana` turns the {C} into one unit restricted by
  `ManaSpendRestrictionDef::PowerstoneV1`: it pays artifact spells and every payment that is
  not part of casting a spell (#726). Entering tapped is the Leveler's instruction, not the
  token's (the ruling), so the token row has no entry-tapped mechanic.
- Invasion Submersible, {2}{U}, Artifact - Vehicle 0/0 (it has no crew; the research note
  expected one): "When this Vehicle enters, return up to one other target nonland permanent
  to its owner's hand. Exhaust - Waterbend {3}: This Vehicle becomes an artifact creature. Put
  three +1/+1 counters on it." The enters trigger targets with Phelia, Exuberant Shepherd's
  `UpToOneOtherNonlandPermanentV1`. Waterbend is paid with the existing cost decisions: the
  exhaust ability is registered as four activated abilities that differ only in how many
  waterbend taps pay the {3}, from zero to three. Ability `k` costs
  `TapControlled { count: k, ArtifactOrCreature }` and the rest of the {3} in mana; the number
  of taps is announced by the ability chosen and the permanents are chosen through the
  ordinary `ChooseCostTargets` choice (Warden of the Inner Sky's cost), the Vehicle itself and
  summoning-sick creatures included, since the cost has no {T}. Every legal payment of the
  printed cost is one of these and no other is offered:
  - the four share one exhaust record per object (`S1qStateV1::exhausted`, written when the
    costs are paid), so none is offered again for that object (702.177a, "Activate only
    once"); a Submersible that changed zones is a new object (400.7) and may activate it
    again (the ruling);
  - a tap that would leave the mana part unpayable (a mana creature the rest of the payment
    needs) is not offered (`retain_payable_waterbend_taps`, called from
    `engine::activation_controlled_cost_candidates` for a pending Submersible activation), and
    a payment is offered only if some choice of its taps leaves its mana payable
    (`activation_allowed`);
  - every payment's mana comes from the engine's one activation total
    (`engine::activation_total_mana_cost`, 601.2f), which the payment, the payable check,
    the tap candidates and the component precheck all read: the printed {3}
    (`waterbend_printed`), plus the increases (Anointed Peacekeeper, Gloom), minus the
    floorless reductions (none apply), minus Forensic Gadgeteer's floored reduction; then the
    payment's taps come off that total (`waterbend_taps_paid`, 601.2h: each tap pays {1}),
    and only then Agatha's Soul Cauldron's conversion, which leaves generic mana alone. A
    payment taps at most three permanents, the generic mana of the waterbend cost, however
    the total changed (701.67b and the ruling), and never more than the total: with the
    Gadgeteer alone the total is {2} and at most two taps; with a Peacekeeper tax alone it is
    {5}, three taps and {2} more; with both it is {4}, three taps and {1} more. The
    Cauldron's conversion cannot reach this ability: the Cauldron grants abilities of
    creature cards (the Submersible is a Vehicle card), its "any color" spending acts on
    colored pips and this cost has none, and the Submersible is a creature only once its
    exhaust ability is used.
  The animation has no duration: the incarnation is recorded (`S1qStateV1::animated`) and
  `engine::object_has_type` answers Creature for it, after the stationed Battleship's check.
  The printed 0/0 and three counters make a 3/3. Dress Down's "Creatures lose all abilities"
  reaches it as it reaches the stationed Battleship
  (`eternal_legacy_e7a_v1::removal_timestamp`), so abilities other effects grant it
  (Shadowspear's trample and lifelink) are lost while Dress Down stays. A control change
  keeps the object, so the animation and the used exhaust ability go with it. Both
  records are absent from snapshots and hashes while empty and drop entries whose object
  left the battlefield as a turn begins.
  Neither is a record of "this turn": both are keyed by the object's incarnation, so the
  turn identity rule (#741) does not apply to them.
- Summon: Bahamut, {9}, Enchantment Creature - Saga Dragon 9/9: "(As this Saga enters and after
  your draw step, add a lore counter. Sacrifice after IV.) I, II - Destroy up to one target
  nonland permanent. III - Draw two cards. IV - Mega Flare - This creature deals damage equal
  to the total mana value of other permanents you control to each opponent. Flying". It is
  the first Saga in the registry that is also a creature (715.1a), so the creature ability
  removers (Dress Down, Oko, Thief of Crowns' Elk, Unable to Scream, Azure Beastbinder) now
  reach a Saga. The rules give a Saga its lore counters and sacrifice it only while it has
  chapter abilities: 715.3c puts the precombat main phase's counter on "each Saga they
  control with one or more chapter abilities", 715.4 and 704.5s sacrifice "a Saga permanent
  with one or more chapter abilities", and 715.3a's entry counter is the Saga's own
  ability; the card's ruling says the same. In the eternal build all three now ask
  `trigger::saga_has_chapter_abilities` (the Saga's printed abilities are active): the
  precombat main phase's counter (`engine.rs`), the entry counter (`event.rs`) and the
  sacrifice (`trigger.rs` and the legend rule's batch in `legend_rule_v1.rs`). A chapter
  that already triggered still resolves when the Saga then loses its abilities (the
  ruling), and a Saga that gets its abilities back resumes: with Dress Down gone, the next
  precombat main phase adds the next counter, and a Saga already at its final chapter is
  sacrificed. A Saga that enters without its abilities gets no entry counter and starts at
  the next precombat main phase after it has them again. The other builds keep their
  behavior (the check is true there). Among the existing Sagas only Urza's Saga can lose
  its abilities in the eternal catalog (Harbinger of the Seas, Blood Moon, Magus of the
  Moon and Alpine Moon set or remove its land types): it now stays without counters and is
  not sacrificed, as the rules have required since the rules change that came with Summon:
  Bahamut (its rulings of 2025-06-06 describe it); once the effect is gone it resumes, and
  one already at its final chapter is sacrificed by the next state-based check
  (`urzas_saga_under_blood_moon_gets_no_lore_counter_and_is_not_sacrificed_both_seats` in
  `eternal_vintage_e4_v1`).
  Chapters I and II are distinct program values with the Leveler's target filter (so
  stack provenance names the right chapter), III is an ordinary draw of two and IV sums
  `object_mana_value` over the other permanents its controller controls as it resolves (an
  opponent's permanents do not count, a token counts 0) and deals that much damage from the
  Saga to the opponent (the ruling); after Bahamut left, it is the last known information
  of the Saga that deals the damage, counting every permanent its controller controls. A
  blinked Bahamut is a new object and starts again at chapter I. A Phyrexian Metamorph that
  enters as a copy of it takes the copied definition after it entered
  (`eternal_vintage_v1::enter_as_copy`), so the copy path now gives it the lore counter
  of 715.3a there, and its chapter I triggers.

The new target filter is classified for the Flagbearer rule as `Single` (it is the target of
triggered abilities and chapters, which the obligation never binds) and added to the
classification test. Each shared path is guarded so the frozen Pauper, FDN and Standard
builds do not change: every new call is under `eternal-fixtures` and returns at once unless
the source is one of these printed names (which occur only in the eternal registry) or the
wave's state holds a record (`object_has_type`, the produced-mana hook, the activation paid
and allowed hooks, the activation total, the tap candidates, Dress Down's creature check
and the Metamorph's copy of a Saga), or the Saga check above, which is true outside the
eternal build; the filter arms in
`standard_cards_v1`, `rules_vector_v1::meaning::targets` and `flagbearer` answer only the new
filter; `engine::activation_mana_payment` became `pub(crate)` without other change.

Urza's Saga grants its colorless tap and Construct ability independently (#1357).
Countering a chapter prevents that grant. Each grant stays with that battlefield
incarnation through a change of copied land or a land-type setter such as Blood Moon
(305.7). A later Alpine Moon can remove it. A save without chapter timestamps for
that incarnation retains the old cumulative interpretation of its highest chapter.
With timestamps, only recorded chapters count. An older save recording only II
cannot distinguish a pre-timestamp I from a countered I, so it grants only II.
The public view still reports the highest chapter gained.

A Stage copying a creature land such as Dryad Arbor reserves the slot after the
printed abilities for its copy ability, even while Spreading Seas removes it.
Viridian Longbow uses the next slot on that host. Abilities borrowed through
Agatha's Soul Cauldron follow both. A Longbow activation keeps the Equipment's
identity on the stack even if the Equipment leaves before the shot resolves.

Limits:

- Waterbend's tap count is announced with the ability (four abilities in the action list for
  one printed ability) rather than as a count chosen while paying; the payments offered are
  exactly the legal ones. The exhaust record is not a field of the policy observations; once
  used, the abilities are absent from the legal actions.

Verification: `tests/eternal/eternal_sideboard_s1q_v1.rs` covers the cast trigger with each
player's permanent, with no target and with an indestructible target, the attack trigger and
the attacking Leveler naming itself, unearth with haste and no cast trigger and its end-step
exile, the Powerstone mana paying an artifact spell and an ability but not a nonartifact spell,
the Submersible's bounce (other permanents only, none), each of the four waterbend payments
with summoning-sick creatures and the Vehicle itself tapped, exhaust once only, the animation
lasting into later turns and the Submersible attacking, a blink resetting exhaust, a mana
creature withheld from the taps, the Gadgeteer reduction alone, a Peacekeeper tax alone and
both together, a countered exhaust activation (still used), the Submersible under Oko's
exchange (still animated and exhausted), Dress Down removing Shadowspear's abilities from it,
a Leveler target that is illegal on resolution (no token), an unearthed Leveler naming
itself (exiled, token created), Bahamut's four chapters with the Mega Flare count and the
sacrifice, Mega Flare with an opponent's permanents and a token, Mega Flare after Bahamut
left, Bahamut under Dress Down (no counter, no sacrifice, resuming once it is gone), its
final chapter resolving after Dress Down arrived, a Metamorph copy of Bahamut entering
with a lore counter, chapters with no target and a blink restarting at chapter I, each in
both seats, and plays a Tron deck against a blue artifact deck through public
schema-5 sessions in both seats under ranked and seeded random policies with replay checks,
including at least one waterbend tap chosen through the session's `choose_cost_target`
action. `tests/eternal/eternal_bo3_v1.rs` plays `legacy-tron` in a seeded best-of-three
match with random sideboarding.

## Vintage Cube

The Magic Online Vintage Cube (the 540-card list effective 2026-10-07) is tracked in #710 with
the same wave recipe. The list is `data/cube_v1/mtgo_vintage_cube_20261007.json`;
`python/tools/cube_coverage_v1.py` counts its cards that are Full in the `eternal-fixtures`
build, and `data/cube_v1/mtgo_vintage_cube_20261007_gaps.json` records the ones that are not (a
Python test keeps that record equal to the registries). Baseline: 292 of 540 Full.

### C1: instants and sorceries

Wave C1 adds 47 instants and sorceries, the tokens two of them make, and Cathar Commando: 46 spells
and Cathar Commando are Full and Bone Shards is Partial, raising the cube to 339 of 540 Full. No C1
card completes a snapshot deck, so `PLAYABLE` and `PLAYABLE_75` are unchanged. It is built as three
sub-modules chained after S1n, each with a build file, a runtime module with its own target
filters, and a test file: C1a (white and blue, `eternal_cube_c1a_v1`), C1b (black and green,
`eternal_cube_c1b_v1`) and C1c (red and multicolor, `eternal_cube_c1c_v1`), the new tail. Behavior
follows each card's current Oracle text, checked against XMage where it has the card. Every draw is
`EffectOp::DrawCards`, so Dredge and the draw replacements apply.

C1a:

- Oust: the creature goes second from the top of its owner's library
  (`LibraryPlacement::SecondFromTop`) and its controller gains 3 life.
- Path to Exile: exile, then the creature's controller (named before the exile) chooses
  whether to search for up to one basic land card, which enters tapped. Winds of Abandon is
  the same with a mandatory search only for a creature that was exiled; its overload exiles
  each creature the caster doesn't control as one batch, then each of their controllers
  searches for that many basic lands.
- Damn: Avatar of Woe's destroy without regeneration; its overload is Decree of Pain's
  simultaneous destroy. Both overloads use wave S1d's machinery.
- Reprieve returns the spell to its owner's hand (it is not a counter, so it also returns a
  spell that can't be countered). Memory Lapse, Remand and Stern Scolding counter and move the
  spell to its named zone; Stern Scolding targets with the new
  `StandardTargetV1::CreatureSpellPowerOrToughnessAtMostTwoV1`.
- Miscalculation: Mana Leak's pay-or-counter for {2}, and cycling {2}.
- Mystic Confluence: its ten multisets of three modes are ten modes (Fiery Confluence's
  layout), each a sequence of its three instances in printed order with every draw a
  `DrawCards` instruction. One filter takes the spell targets, then the creature targets, and a
  target may be named twice. Each counter asks the spell's controller to pay {3} unless they
  can't or the spell can't be countered.
- Unexpectedly Absent: the new `LibraryPlacement::BeneathTop(X)`; a library with fewer than X
  cards puts the permanent on the bottom.
- Occult Epiphany: draw X, a hidden choice of X cards to discard, then a 1/1 white flying
  Spirit for each card type among them.
- Timetwister has Echo of Eons' text and program. Time Spiral marks itself to be exiled as it
  finishes resolving, shuffles both hands and graveyards into their libraries, then each player
  draws seven through `DrawCards`, the active player first (see "Each player draws" below), and
  its controller untaps up to six lands. Between the two
  players' draws, `C1aOpV1::StopIfWonV1` drops the rest of the program if a draw won the game
  (Jace, Wielder of Mysteries). Both interpreters now stop on their own after such a win (see
  the program stop below), so this local stop is kept but no longer needed.

C1b:

- Damnation is Wrath of God's program, Imperial Seal is Vampiric Tutor's, Entomb searches to the
  graveyard, Night's Whisper and Infernal Grasp are plain sequences, and Mutagenic Growth is a
  +2/+2 pump with a Phyrexian mana cost.
- Hymn to Tourach and Mind Twist discard at random through `GameState::random_hand_cards_v1`,
  all cards at once.
- Bloodchief's Thirst: kicker {2}{B} widens its target (`kicked_target_spec`).
- Bone Shards: its "sacrifice a creature or discard a card" additional cost is a choice between
  two additional costs, carried as the spell's two modes (see "Choice between additional costs"
  below). Wave C1 registered it Partial with Demand Answers' earlier shape, where the sacrifice
  was an alternative cost; #715 made it Full.
- Chain of Smog: the target player chooses two cards to discard, then may copy the spell for
  any player (Chain of Vapor's copy). The copy is free, so a policy that always copies never
  stops; session games play the card under the random policy only.
- Collective Brutality: escalate as the seven nonempty sets of its three modes, one target slot
  per chosen targeting mode. Each mode beyond the first adds a discard to the cost, and a set
  that needs more discards than the hand holds is not offered.
- Natural Order: sacrifices a green creature (`PermanentFilter::GreenCreatureV1`) and searches
  for one (`LibraryCardFilter::GreenCreatureV1`, fingerprint 66).
- Pest Infestation: X is at least the number of targets, and a target is offered only while an
  X that covers it is payable. Its legal targets are destroyed as one batch, then it creates
  twice X Pest tokens (a new row and `Subtype::Pest`).
- Tamiyo's Safekeeping grants hexproof and indestructible until end of turn and gains 2 life.
- Cathar Commando joins the eternal registry with the FDN recipe it already has.

C1c:

- Flame Slash, Sear and Tarfire are fixed damage; Tarfire is a Kindred Instant with the Goblin
  subtype (the Kindred type arrived with #716). Traumatic Critique deals X, then draws two and
  discards one.
- Wheel of Fortune: each player discards their hand, the active player first, then each draws
  seven, the active player first, with the same stop between the draws as Time Spiral.
- Lingering Souls: two Spirit tokens (the new "White Flying Spirit Token" row, shared with Occult
  Epiphany) and flashback {1}{B}.
- No More Lies: pay {3} or the spell is countered and exiled
  (`engine::counter_stack_item_by_id_to_zone`).
- Mine Collapse: its alternative cost (sacrifice a Mountain) is offered only on its controller's
  turn (`AltCostCondition::YourTurnV1`).
- Kolaghan's Command: "choose two" as its six pairs, resolved in printed order, each mode skipped
  if its own target is illegal. The target player's discard is the module's own choice, so it can
  precede the other mode.
- Dead // Gone: a split card in the Adventure form (Fire // Ice's shape).
- Delayed Blast Fireball: foretell (Behold the Multiverse's machinery); it deals 5 instead of 2
  when cast from exile, as one batch to the opponent and their creatures.
- Flashback: Snapcaster Mage's grant as a spell.
- Impractical Joke: `EffectOp::DamageCannotBePreventedThisTurn`, then 3 damage to up to one target;
  with an illegal only target it does nothing.
- Escape to the Wilds: five impulse-drawn cards playable until the end of the controller's next
  turn, and one additional land play this turn (`C1cStateV1::extra_land_plays`).
- Expressive Iteration: two hidden choices (hand, then bottom); the third card is exiled and
  playable this turn.
- Fire Covenant and Vicious Rivalry pay X life as an additional cost (Toxic Deluge's hook). Fire
  Covenant's division is one target pick per damage (Fire // Ice's convention), capped by the
  caster's life and at 64 picks, and X is the number of picks. Vicious Rivalry destroys each
  artifact and creature with mana value X or less.
- Pillage the Bog: looks at twice the controller's land count
  (`LibraryLookCount::ControllerLandsTwiceV1`), and plot {1}{B}{G}.

Known limits shared with earlier waves, tracked in #710: a granted flashback does not add a
second cost to a card that has flashback (Flashback, as Snapcaster Mage).

Conventions fixed under #717:

- Optional searches. A "may search" asks the searching player first, with declining as the first
  option (`eternal_cards_v1::may_search`, the shape Solemn Simulacrum and Krosan Tusker already
  had). A player who declines neither searches nor shuffles; a player who searches may still find
  nothing when the search names a quality (701.23b), and then shuffles, also when the library
  holds no matching card. This covers Path to Exile, Ghost Quarter, Erode, White Orchid Phantom,
  Sundering Eruption (the new leaf `E8aOpV1::BasicLandSearchTappedV1` searches after the choice),
  Assassin's Trophy (the opponent chooses), Flagstones of Trokair, Recruiter of the Guard,
  Stoneforge Mystic, Goblin Engineer, Spellseeker, Goblin Matron, Yavimaya Granger, Heliod's
  Pilgrim, Heaped Harvest, Golos and Veteran Explorer (each player chooses, its controller first,
  the order the card already had; 101.4 would ask the active player first). Mandatory searches
  (Winds of Abandon, the fetch lands) are unchanged.
- Unrestricted searches. A search for "a card" names no quality, so it must find one while the
  library has one (701.23d): Entomb's `SearchLibraryCardsToDestination` with
  `LibraryCardFilter::AnyCard` must find its maximum, or every card of a smaller library, and
  Vampiric Tutor, Imperial Seal and Beseech the Mirror must find one card. The prompt, the answer
  and the coordinator all check the minimum.
- Program stop after a win. When a player wins the game during a resolution (Jace, Wielder of
  Mysteries replacing a draw), the game is over at once (104.1, 104.2a): in the eternal build the
  plain interpreter's `Sequence` and the resumable interpreter's frame loop stop before the next
  instruction (`owned_draws_v1::program_stops_after_win`), dropping the resolution's Coveted Jewel
  and Paradoxical Outcome draw records as a Jace choice that wins already did. A player who can't
  lose keeps the program running, and an owned draw instruction stops itself through its journal.
  A loss for drawing from an empty library without Jace is a state-based action (704.5b), not an
  effect, so "each player draws" still lets both players draw. Scrawling Crawler's "each player
  draws" is the shape that needed it; the local stops of Time Spiral, Wheel of Fortune and the
  owned draws stay.
- Draw replacement origins. The choice between two competing draw replacements (Jace, Wielder of
  Mysteries and Hullbreacher, 616.1) finds a definition-owned draw anywhere below the root of its
  program (`effect::jace_draw_replacement_origin`): through a `Sequence`, a `Choice` option, the
  unpaid branch of a payment, and a `Conditional` only through the branch its condition selects
  at that moment. Smuggler's Copter's loot is the first draw this reaches.
- Pay-then-draw. "You may discard a card. If you do, draw N cards" (Improvised Act, Pursue the
  Past, Melded Moxite, Ragged Short Spear) is the eternal leaf `E7bOpV1::MayDiscardThenDrawV1`
  instead of the legacy optional cost: its controller picks up to one card from hand
  (`E7bChoiceV1::DiscardThenDrawV1`, hidden from the opponent; finishing with none declines, and
  an empty hand asks nothing), and after the discard the draw is the leaf's next instruction, so
  dredge (702.52) and the choice between competing draw replacements are offered for it as for
  any other draw of the program. Quantum Riddler's extra draw on such a draw follows the limit
  recorded for nested draws above.
- Leaf-staged draws. A definition-owned leaf that stages its draw at its own path as it resolves
  declares that draw to the origin check (`effect::leaf_staged_draw`: the drawer, the most cards
  and the frames it stages below the draw), so the choice between Jace and Hullbreacher is
  offered on each of its draws: Occult Epiphany's X cards (above its discard stage) and the
  pay-then-draw leaf.
- Each player draws. "Each player draws" (Wheel of Fortune, Time Spiral, Faerie Mastermind's
  ability) starts with the active player (101.4): `eternal_cube_c1a_v1::each_player_draws` is a
  `Conditional` on `EffectCond::ControllersTurnV1` whose branches draw for the controller first
  on their own turn and for the opponent first otherwise (a flashed sorcery, or the Mastermind
  activated on the opponent's turn), with the stop between the two draws in both. With Jace on
  both sides this decides the winner, and with dredge or Hullbreacher who chooses first.
- Linked exile after the source left. A card exiled by Currency Converter's "may exile" trigger
  is linked to the Converter incarnation whose trigger it is, also when that Converter left the
  battlefield before the trigger resolved (607.2a): a release ability of that incarnation already
  on the stack still finds the card. A later incarnation never reads the link.
- Delayed triggers see the event. Currency Converter's discard trigger and Staff of the
  Storyteller's token trigger check their sources as the event happens (603.2), not when the
  triggers are collected: `note_discard` and `note_token_created` (called as each token creation
  commits) record the Converters and Staffs their player controlled then, so a source destroyed
  later in the same resolution (Kolaghan's Command making its controller discard and then
  destroying the Converter) still triggers, and a Staff that arrives later does not. Whether a
  token is a creature is recorded as it is created too, and not read again at the collection: a
  token made a creature by a later operation does not count, and a creature token that loses
  that status before the collection still does. A token copy of a transformed permanent enters
  with its back face up (707.8a); the copy helper that commits it with its front face and turns
  it right after settles the recorded status once that face is on (Reflection of Kiki-Jiki
  copying another Reflection). A snapshot written before this
  change in the middle of a resolution, after a token was created and before the next trigger
  collection, has no note and loses that Staff trigger; such a pending state is not carried
  across the change. Known limit: Staff triggers once per trigger collection in which its
  controller created creature tokens, so two separate token-creating instructions of one
  resolution give one story counter. Ocelot Pride with the city's blessing does that: its end
  step ability creates a Cat and then, as a second instruction, copies of the tokens that
  entered this turn, which should be two Staff triggers.
- Counter costs and the charge leaf. Devoted Druid's -1/-1 cost counter and the charge counters
  of `E7aOpV1::AddChargeCountersV1` (Blast Zone's X, Staff of the Storyteller's story counter)
  always go through `doubling_season_v48::counter_amount`, as a cost and as an effect, so a
  replacement that names any counter being put (Innkeeper's Talent at level 3) applies to both
  and Doubling Season's "an effect" only to the second. Counters a permanent enters with
  (sunburst, Blast Zone's entry counter) are not yet modified.
- Sunburst on a copy. Phyrexian Metamorph's cast records its colors spent, like Engineered
  Explosives' and Pentad Prism's, and a Metamorph that enters as a copy of either gets a charge
  counter for each color spent to cast it (702.44a); a copy of Engineered Explosives also keeps
  that count for its sacrifice ability. By the rules a Metamorph put onto the battlefield without
  being cast would enter as such a copy with no counters, since no mana was spent to cast it. The
  engine does not offer that copy: the guarded copy menu of a Metamorph that was not cast (Reanimate)
  refuses Pentad Prism and Engineered Explosives as unsupported entry forms, and Animate Dead and
  Shallow Grave put a Metamorph onto the battlefield without any copy choice (an existing limit).

A batch is one event for replacement effects (614.1, 614.6): the name-keyed graveyard
replacements (Rest in Peace, Leyline of the Void, Dauthi Voidwalker, with Yawgmoth's Will, Suplex,
Lunarch Veteran and unearth before them in the same order as for a single event) are decided for
every member before any member moves (`event::pre_apply_batch_zone_replacements_v1`), for an
effect batch, a sacrifice group and a state-based death group alike. A cost that sacrifices
several permanents commits as one group whenever such a replacement applies to one of them (Dread
Return's flashback sacrificing a Rest in Peace that Opalescence animates). A member that a finality
counter or an exile-if-it-would-die shield applies to is left out: those general replacements apply
first, as for a single event, so it gets no void counter. A Rest in Peace or Dauthi
Voidwalker destroyed in the batch still exiles the other members (Pest Infestation, every
sweeper, Pestilence). Containment Priest's entry replacement is decided at the same point (614.12):
only a Priest already on the battlefield exiles an entering nontoken creature, not one that enters
in the same batch (Exhume, a copied Show and Tell, Parallax Wave). One that leaves in the batch
still does (Goblin Welder).

A Phyrexian Metamorph that isn't cast and becomes Mox Diamond discards its land after the copy
choices of the whole batch, and only if it enters. One that Containment Priest exiles as a creature
never enters (614.6, 614.12), so it costs no land. This is the same for a batch and for a single
card (Exhume, Stronghold Gambit, Reanimate, Goblin Welder, Aether Vial). Without a discard the card
goes to the graveyard in the batch. A Dauthi Voidwalker that enters in that batch doesn't exile it,
only one that was already on the battlefield (614.4).

Granted abilities follow the timestamps of the effects that remove abilities (613.7), with the
check `continuous_characteristics_v1::granted_ability_survives`, which leaves out a land-type
setter (305.7). A static keyword grant from another permanent has that permanent's timestamp:
Samut, Hazoret's Champion's haste, Marwyn, the Preserver's hexproof, Goblin Warchief's haste and
Sterling Grove's shroud end on a host whose abilities a later Dress Down, Unable to Scream or
Azure Beastbinder removes, and apply on a host whose abilities an earlier one removed. An
animated land's keywords (Celestial Colonnade's flying and vigilance) have the timestamp of the
animation (`animation_keywords`), and Dress Down applies to an animated land, whose creature type
comes from the resolved ability. Creeping Tar Pit's "can't be blocked this turn" is a rule effect
of the resolved ability, not an ability, so it stays under a removal and under an Aura that
replaces the animation's characteristics (Witness Protection). Protection from a color until end
of turn (Sejiri Steppe, Mother of Runes, Giver of Runes' colors and colorless, Glory, Crimson
Acolyte, Eowyn, Fearless Knight) is stored with the timestamp of its effect in E9a's
`timed_protections` (appended to the state and hashed under its own tag only when it holds a
record), so a later removal ends it and an earlier one does not; Benevolent Blessing's
protection has the Aura's timestamp. Anger's haste from a graveyard keeps applying under a
removal: its effect's timestamp would be the time Anger entered the graveyard (613.7d), which is
not recorded.

Each sub-module's test file covers every card's printed text in rules tests (costs, both sides of
each condition, illegal targets) and plays decks of its cards through public schema-5 sessions
in both seats under ranked and seeded random policies with replay checks.

### Choice between additional costs (#715)

Bone Shards ("sacrifice a creature or discard a card") and Demand Answers ("sacrifice an artifact
or discard a card") each offer two additional costs. The caster announces which one they pay
together with the spell's other choices, before targets and before any payment (601.2b). That is
where and how a mode is chosen, so `eternal_cost_choice_v1` carries the choice as the spell's two
modes: mode 0 pays the first printed cost and mode 1 the second, both with the card's one target
shape and program. A mode whose cost cannot be paid is not offered, and with one payable cost
nothing is asked. A human prompt names the cost each mode pays.

Before #715 the second cost of each card was an alternative cost of the same mana that skipped the
discard. A cast for another alternative cost could then not choose it: with flashback granted by
Snapcaster Mage, no card in hand and a creature, Bone Shards was refused although sacrificing the
creature pays for it. The same held for a cast without paying the mana cost. With the two modes
the choice holds for a cast for the mana cost, for a granted flashback and for a cast without
paying the mana cost, and Bone Shards is Full. Two limits are shared with the other cards that
have additional costs: a granted escape (Underworld Breach) refuses every card with an additional
cost, and a retrace cast (Wrenn and Six's emblem) cannot use a sacrifice cost, because a cast
cannot stage two object choices. Each card's `additional_cost` stays its discard, which opens the
cast's discard stage; the chosen mode names the cost that is really paid.

Bitter Triumph ("discard a card or pay 3 life") has the same printed shape but keeps its earlier
registration: the discard is its additional cost and paying 3 life an alternative cost of the same
mana that skips the discard. The Eternal actor's printed contract for the reported mainboards
(`eternal_actor_printed_v1`) describes that shape, so changing it is a change of that contract.
Its known limit stays: a cast for another alternative cost (a granted flashback, a cast without
paying the mana cost) cannot pay 3 life instead of discarding.

Merged after wave C4, this change brings the cube to 439 of 540 Full.

### C2: lands and mana

Wave C2 adds 42 lands and mana cards, raising the cube to 381 of 540 Full. It is three sub-modules
chained after C1c: C2a (22 lands with an entry choice or a typed tap, `eternal_cube_c2a_v1`), C2b
(nine utility lands, `eternal_cube_c2b_v1`) and C2c (ten mana artifacts and Fastbond,
`eternal_cube_c2c_v1`), the new tail.

C2a:

- The ten shocklands: "As this land enters, you may pay 2 life. If you don't, it enters tapped."
  They use Soporific Springs' as-enters life payment, now parameterized by its life cost
  (`e3::entry_life_cost`: 2 for these lands, 3 for the modal land faces). The choice is offered
  however the land enters the battlefield; a controller with less than 2 life is not asked and the
  land enters tapped. Each has two basic land types, so fetchlands find it.
- Multiversal Passage: a five-way basic land type choice as it enters, then the same life payment.
  The chosen type is a record of that incarnation and joins wave E8a's land-type setter chain, so
  it gives the subtype, the mana color and "controls a Swamp" checks.
- Indatha, Ketria, Raugrin, Savai and Zagoth Triome, Raffine's Tower and Xander's Lounge join the
  `TRIOMES` table (enter tapped, three basic types, cycling {3}); Blazemire Verge and Bleachbone
  Verge join `VERGES`; Botanical Sanctum joins `FASTLANDS`; Commercial District is a surveil land.
- Entering tapped is decided as the permanent would exist on the battlefield (614.12). A land's
  own printed rule ("enters tapped", "enters tapped unless") is read before the move and dropped
  once the land is placed if a Moon effect (Blood Moon, Magus of the Moon, Harbinger of the Seas,
  Vision Charm, Alpine Moon) already removes its abilities (`event::printed_entry_rule_removed_v1`),
  as the shocklands and Multiversal Passage skip their choice. The effects of other permanents
  (Archon of Emeria, Root Maze, Spider-Woman) are checked after placement on the current types and
  the controller it entered under, so a Mycosynth Lattice or an Opalescence counts; a tap from
  another source is never undone by the Moon check.

C2b:

- Sunbaked Canyon and Waterlogged Grove have Horizon Canopy's shape. Mana Confluence pays 1 life as
  the cost of its mana ability, down to 0 life.
- Library of Alexandria: its draw is an activated ability allowed only with exactly seven cards in
  hand, checked on activation.
- Celestial Colonnade and Creeping Tar Pit enter tapped and animate until end of turn (Ghitu
  Encampment's `AnimationDef`): a 4/4 with flying and vigilance, and a 3/2 that can't be blocked.
- Fabled Passage: the new `LibrarySearchDestinationV1::BattlefieldTappedUntapWithFourLandsV1` puts
  the basic land onto the battlefield tapped, shuffles, then untaps it if its controller controls
  four or more lands.
- Abandoned Air Temple: enters tapped unless its controller controls a basic land
  (`EntersTappedUnlessControllerDef::ControlsBasicLandV1`), and its activated ability puts a +1/+1
  counter on each creature its controller controls.
- Shelldock Isle: hideaway 4 (Collector's Cage's machinery) and
  `EffectOp::PlayHideawayIfLibraryTwentyOrFewerV1`, which reads either player's library. The hidden
  card stays hidden from the opponent.

C2c:

- Talisman of Creativity, Curiosity, Dominance and Progress join the `PAINLANDS` table: {C}, or one
  of two colors with 1 damage to their controller.
- Mind Stone has Horizon Canopy's sacrifice-and-draw recipe. Basalt Monolith taps for {C}{C}{C},
  does not untap during the untap step and untaps for {3} (Grim Monolith's rows).
- Candelabra of Tawnos: X is enumerated as abilities 0 to 8 (Blast Zone's convention), and ability
  X targets exactly X distinct lands on activation (`C2cTargetV1::LandsV1`), untapping the ones
  still legal at resolution.
- Coalition Relic: a charge counter ability, and at the beginning of its controller's first main
  phase it removes its charge counters and adds one mana of any color for each, one color choice
  per counter.
- Fastbond: any number of land plays, and 1 damage to its controller for each land played after the
  first each turn. Lands put onto the battlefield by effects do not count.
- Pentad Prism: sunburst (Engineered Explosives' record of colors spent) and a mana ability whose
  cost removes a charge counter.
- Everflowing Chalice: multikicker {2} through `eternal_cube_c2c_v1::multikicker_cost`, a
  name-keyed table any later multikicker card joins. The kick count is announced like replicate's,
  added to the payment once per kick and read by the program as its X; the Chalice taps for {C} for
  each charge counter (`ManaAbilityAmountDef::ChargeCountersOnSourceV1`). Kicks, replicate and
  splice are additional costs, so their count is still announced and paid when the spell is cast
  without paying its mana cost (cascade, Omniscience, Bolas's Citadel); only an X in the mana cost
  is then 0.

Limits shared with earlier cards: a declined life payment taps the land right after it enters
(Soporific Springs), a hidden land is playable from a resolving effect only as the first land of
the turn (Collector's Cage), and Pentad Prism and Everflowing Chalice pay through explicit mana
actions rather than the automatic payment planner (Gaea's Cradle).

### C3: creatures and artifact utilities

Wave C3 adds 31 cards and six tokens: 30 were Full and The Mightstone and Weakstone Partial (it
became Full with #726), raising the cube to 411 of 540 Full. It is three sub-modules chained after
C2c: C3a (ten cheap creatures, `eternal_cube_c3a_v1`), C3b (eleven creatures,
`eternal_cube_c3b_v1`) and C3c (ten artifacts, `eternal_cube_c3c_v1`), the new tail. Guardian
Scalelord waits for a later wave: its backup ability must grant an attack trigger until end of
turn.

C3a:

- Auriok Salvagers returns an artifact card with mana value 1 or less (Goblin Engineer's filter).
  Bloodbraid Challenger has cascade (Boarding Party's triggers), haste and escape. Cascade hits a
  card by its own mana value, then casts it only as a spell whose mana value is less than the
  cascade spell's (`E5bChoiceV1::PaidCastBelowV1` carries the limit into the resolution cast's
  `maximum_mana_value`): Imodane's Recruiter (3, from the Standard catalog the eternal build
  includes) is a hit for Bloodbraid Challenger, but its Train Troops (5) is not offered. Death-Greeter's
  Champion has dash (Ragavan's alternative cost and end-step return) and backup with double strike
  (Saiba Cryptomancer's op).
- Embereth Shieldbreaker // Battle Display is an Adventure card (Brazen Borrower's shape).
  Formidable Speaker's "may discard, then search" is the module's own choice. Iron-Shield Elf and
  Harvester of Misery discard as a cost; Luminarch Aspirant puts its counter at the beginning of
  combat.
- Giver of Runes: Mother of Runes' choice with a sixth option, protection from colorless, stored as
  an E9a protection record for `ManaColor::C` and read by the shared protection checks (targeting,
  damage, blocking, colorless attachments falling off).
- Devoted Druid: its -1/-1 counter is a cost, paid in the `activation_paid` hook as the ability
  goes on the stack (Parallax Wave's convention). A creature that has the ability through Agatha's
  Soul Cauldron pays it too.

C3b:

- Exalted is `EXALTED_SOURCES`, a name table with each card's instances: when exactly one creature
  is declared as an attacker, one delayed trigger per instance among the attacking player's
  permanents gives it +1/+1 until end of turn. Noble Hierarch and Ignoble Hierarch are its rows; a
  later exalted card adds one.
- Samut, Hazoret's Champion and Marwyn, the Preserver grant haste to creatures and hexproof to
  lands through E9a's `granted_keywords`. Spider-Woman, Stunning Savior makes artifacts and
  creatures enter tapped when they enter under an opponent's control, face-down permanents
  included.
- Walking Ballista: {X}{X}, entering with X counters (Stonecoil Serpent's op), {4} for a counter,
  and a removed counter for 1 damage. Spellseeker searches with
  `LibraryCardFilter::InstantOrSorceryManaValueAtMostV1(2)` (fingerprint 67).
- Oliphaunt has mountaincycling and an attack trigger on another creature; Stingcaster Mage is
  Snapcaster Mage's grant with haste; Third Path Iconoclast makes a Soldier artifact token;
  Tireless Tracker makes Clues and grows when one is sacrificed.

C3c:

- Lightning Greaves (shroud, haste, equip {0}), Pyrite Spellbomb, The Echoverse Fulcrum, and
  Shorikai, Genesis Engine (crew 8; draw two, discard one, then a Pilot token, in printed order).
- Retrofitter Foundry and Thopter Foundry, with Servo, Thopter (colorless and blue) and Construct
  tokens, `Subtype::Servo` (580), `Thopter` (581) and `PermanentFilter::NontokenArtifactV1`.
- Relic of Sauron taps for two mana in any combination of blue, black and red: the three same-color
  pairs are its primary ability, and the three mixed pairs are additional mana abilities keyed by
  the colors it does not make (white for blue-black, green for blue-red, colorless for black-red),
  because a mana action is identified by its source and one color.
- Currency Converter keeps a ledger of the cards exiled with it; its discard trigger and its
  release ability (a Treasure for a land, a Rogue for a nonland card) read that ledger. Staff of
  the Storyteller counts story counters as charge counters and triggers once per resolution that
  created creature tokens.
- The Mightstone and Weakstone: a modal entry trigger, and `Subtype::Powerstone` (582) mana under
  `ManaSpendRestrictionDef::PowerstoneV1`. That mana "can't be spent to cast nonartifact spells"
  (106.6), so it pays every other cost. The spell planners admit it only for an artifact spell
  (`mana::restriction_permits`), so a tax or cost increase on casting a nonartifact spell, which is
  part of that spell's total cost (601.2f), still refuses it. Every payment that is not part of
  casting a spell admits it through `mana::plan_noncast_payment_v1`: the restricted units join a
  projected ordinary pool, as `plan_activation_mana_v1` admits ability mana, and the plan spends
  them before ordinary mana of the same color. That covers `mana::can_pay` (ward and "unless its
  controller pays" taxes, plot, upkeep and other resolution payments),
  `can_pay_excluding_sources` (mana ability costs, turning a permanent face up, an ability's
  convoke remainder), the resolution bridge `engine::pay_effect_mana` (foretell, a companion's
  {3}, suspend, echo) and Shanna's pay-and-draw. A miracle cost is a cost of casting the card, so
  it is paid through `engine::pay_effect_cast_mana`, which admits the mana only for an artifact.

Limits: the stone is not an automatic payment source (like Pentad Prism), so its mana is spent
only after an explicit mana action floats it. The other restricted classes (creature, legendary,
subtype, chosen type, artifact spell, colorless Eldrazi and noncreature spell mana) keep their
existing payment paths; whether each may also pay a ward, tax or special action is not decided
here.

With #726 merged after #715 the cube stands at 440 of 540 Full.

### C4: trigger creatures, Equipment and Vehicles

Wave C4 adds 27 cards, raising the cube to 438 of 540 Full. It is three sub-modules chained after
C3c: C4a (eight creatures with cast, draw and copy triggers, `eternal_cube_c4a_v1`), C4b (nine
creatures with magecraft and per-turn counters, `eternal_cube_c4b_v1`) and C4c (eight Equipment and
two Vehicles, `eternal_cube_c4c_v1`), the new tail.

C4a:

- Displacer Kitten flickers up to one other nonland permanent its controller controls on each
  noncreature cast. Forensic Gadgeteer investigates on artifact casts and takes {1} of generic off
  activated abilities of its controller's artifacts, mana abilities with a mana cost included,
  never below one mana. An activation's total (`activation_total_mana_cost`, used by both the
  payment and its legality check) is the mana cost, plus the taxes (Anointed Peacekeeper, Gloom),
  minus the floorless reductions (Eiganjo's channel), minus the Gadgeteer's, whose floor is checked
  against that total (601.2f), so a taxed ability with no mana cost of its own is reduced too.
  Agatha's Soul Cauldron's "as though it were mana of any color" applies last: it changes how
  the total is paid, so colored mana is never reduced as generic.
- Faerie Mastermind (`OpponentDrawsSecondCardEachTurnV1`) and Ledger Shredder
  (`PlayerCastsSecondSpellEachTurnV1`, connive) read the engine's per-player draw and cast
  counters. The Mastermind's shared draw is active player first, with the stop between the two
  players' draws.
- Jacked Rabbit enters with X counters, draws when cast with X of 5 or more, and makes Rabbit
  tokens equal to its power when it attacks. Bristly Bill, Spine Sower puts a counter on a creature
  on landfall and doubles the counters on its controller's creatures.
- Lutri, the Spellchaser: companion with the distinct-names deck condition, and an
  enters-after-cast trigger that copies a target instant or sorcery spell its controller controls,
  with a keep-or-change choice per target. Caustic Bronco: saddle 3 is a crew cost at sorcery
  speed, recorded for the turn and read by its attack trigger. Saddle is not crew, so a Pilot
  token's "crews Vehicles as though its power were 2 greater" counts only for a Vehicle's crew.
- New subtypes: Vedalken (600), Horse (601), Mount (602).

C4b:

- Sedgemoor Witch and Witherbloom Apprentice: magecraft. The cast half is a printed trigger; the
  copy half is found at trigger collection by scanning the stack for instant and sorcery copies not
  yet reported. The Witch has ward (pay 3 life) and makes Pest tokens.
- Omnath, Locus of Creation and Scythecat Cub count how many times their landfall ability has
  resolved this turn (`C4bStateV1::resolutions`, keyed by the source incarnation), so a countered
  trigger is not counted.
- Pompous Battlemage // Improvised Act extends wave E7b's prepared mechanism to a second card; a
  permanent that enters face down or without its abilities does not enter prepared. Sage of the
  Skies copies itself when cast after another spell that turn; the copy of a permanent spell
  becomes a token. Ouroboroid uses last-known power recorded as it leaves.
- Okoye, Mighty and Adored marks its target creature for the turn and grants double strike and
  trample when it attacks the monarch. Screaming Nemesis deals the damage it took to any other
  target (the rule belongs to its own trigger, not to abilities granted to it), and a player
  damaged that way can't gain life for the rest of the game.

C4c:

- Living weapon (Nettlecyst, Kaldra Compleat) and For Mirrodin! (Glimmer Lens) create their token
  and attach the Equipment in one resolution (`CreateTokenAndAttachSource`), with Phyrexian Germ
  (`Subtype::Germ`, 620) and Rebel (`Subtype::Rebel`, 621) token rows.
- Skullclamp draws two when the equipped creature dies, recorded as the creature leaves so the
  Equipment and its host leaving together still draw. Umezawa's Jitte gains two charge counters per
  combat damage wave and has three counter-removing abilities. Kaldra Compleat exiles each creature
  its host deals combat damage to.
- Sword of the Meek returns from the graveyard when a creature that is 1/1 as it enters comes under
  its owner's control (the size is recorded at entry, after entry counters, so Nettlecyst's Germ,
  which enters 0/0, does not count). Iron Man Armor animates and detaches itself when it becomes a creature, and its
  ability does nothing while it is already one. Astrologian's Planisphere has job select, and its
  triggers belong to its host creature.
- Smuggler's Copter (crew 1, loot when it attacks or blocks) and Esika's Chariot (crew 4, two Cat
  tokens, and a token copy when it attacks).

### Kindred card type

`CardType::Kindred` (#716) is appended to the card type enum, so every earlier variant keeps its
discriminant and serialized name, and `CardType::ALL` lists all eight types in that order. The
registry has three printed Kindred cards, each a Kindred Instant: Tarfire (Goblin), Kozilek's
Command (Eldrazi) and Faerie Trickery (Faerie). No Pauper, FDN or Standard card is Kindred, so
those catalog hashes are unchanged; the eternal catalog hash moves with the three rows, and the
build rejects a Kindred row without another card type (308.1).

Kindred counts as a card type and changes nothing else. Delirium, Nethergoyf and Barrowgoyf count
types through `CardType::ALL`, and Occult Epiphany and Atraxa read the printed types, so Tarfire in
a graveyard adds two types and Occult Epiphany discarding it makes two Spirits. The cards are cast,
countered and put into a graveyard as instants, and Kindred is not a permanent type (110.4b).
Their subtypes are creature types (308.3), which the engine already reads on any spell (the
Goblin Warchief and Eye of Ugin cost reductions, Faerie Trickery's "non-Faerie spell", so one
Faerie Trickery cannot counter another), while Cavern of Souls pays only for creature spells and
Goblin Lackey puts only permanent cards onto the battlefield. Serra's Emissary does
not offer Kindred, so its menu keeps seven options: every Kindred card here is also an instant,
so naming Instant covers them.

Readers of card types outside the rules keep their output for every earlier card. Policy
observation v5's six type bits (`CardTypeFlagsV2`, also read by the flat policies, the native
tensorizers and the human views) have no Kindred bit, as they have no Planeswalker bit, so a
Kindred instant sets only its instant bit, exactly as before, and the card's identity is
reported beside it. `SourceTypesV1`'s seven fixed bits also leave Kindred out; no hexproof or
protection in the catalog names it. The public forms that list an object's types (Elenda,
Drake Hatcher, Niv-Mizzet, the optional-trigger forms, Phoenix and the Premodern ordered
graveyard) take their list from `CardType::ALL`, whose first seven entries are their former
literal list, so a Kindred object lists Kindred and every other object is unchanged; the Python
Limited validators accept only the seven earlier names, so they refuse a Kindred form.
`rules_vector_v1` has no Kindred facet and refuses a Kindred card. The eternal printed-program
encoder admits only its named card pool, which has no Kindred card.

### C5: statics, token makers, reanimation and each-player spells

Wave C5 adds 25 cards and seven tokens, raising the cube to 465 of 540 Full. It is four sub-modules
chained after C4c: C5a (seven creatures with statics, mana and counter state,
`eternal_cube_c5a_v1`), C5b (six token makers, `eternal_cube_c5b_v1`), C5c (reanimation spells and
enchantments, a sweeper and a land, `eternal_cube_c5c_v1`) and C5d (each-player decision spells and
hidden-zone artifacts, `eternal_cube_c5d_v1`), the new tail. Orcish Lumberjack, Urza, Lord High
Artificer and Vivi Ornitier wait for extended mana ability definitions, and Springheart Nantuko for
a bestow cast without X.

C5a:

- Delighted Halfling taps for {C}, or for one mana of any color under
  `ManaSpendRestrictionDef::LegendarySpell` (Plaza of Heroes' rows); a legendary spell paid with
  that mana is marked uncounterable (Cavern of Souls' list).
- Fanatic of Rhonas: ferocious is an additional mana ability that makes {G}{G}{G}{G} under
  `ManaAbilityConditionDef::ControllerControlsCreatureWithPowerAtLeastV1(4)`. It is keyed by {C},
  a color it does not make, because the primary ability owns {G} (Relic of Sauron's convention).
  Eternalize is Sacred Cat's embalm recipe with a 4/4 black Zombie token row that keeps both mana
  abilities.
- Carnage Interpreter discards its controller's hand and investigates four times; its +2/+2 and
  menace are read live while that player has one or fewer cards in hand. Keen-Eyed Curator keeps a
  ledger of the cards exiled with it and reads its +4/+4 and trample from the card types among
  those still in exile.
- Baloth Prime enters tapped with six stun counters (none when it enters without its abilities)
  and, whenever its controller sacrifices a land, makes a tapped Beast token and untaps, which
  removes a stun counter instead (122.1g). Alpha Deathclaw's monstrosity is a mark on its
  incarnation, and its entry and becomes-monstrous triggers are one leaf; the second is queued
  for the creature's controller as it becomes monstrous, if it still has its abilities. Ginger,
  Queen of Sweets makes its controller the monarch and creates a Gingerbrute token (a {1}
  artifact creature) at the beginning of each upkeep while they are the monarch.

C5b:

- Worldspine Wurm makes three Wurm tokens when it dies and shuffles itself into its owner's
  library when it is put into a graveyard from anywhere
  (`C5bTriggerV1::PutIntoGraveyardFromAnywhereV1`, which functions from the graveyard).
- Myr Battlesphere makes four Myr tokens; its attack trigger is the module's own choice of any
  number of untapped Myr to tap, then the pump and the damage to the player or planeswalker it
  attacks.
- Mole Man, Moloid Master lets its controller play lands from their graveyard (a land-play source
  next to Crucible of Worlds') and makes a Moloid token on landfall. Torsten, Founder of Benalia
  reveals seven cards for a multiple choice (Atraxa's shape), puts the rest on the bottom in a
  random order and makes seven Soldier tokens when it dies.
- Titania, Protector of Argoth returns a land card, and makes a 5/3 Elemental whenever a land its
  controller controls is put into a graveyard from the battlefield
  (`C5bTriggerV1::ControlledLandToGraveyardV1`, which also sees a land that leaves together with
  Titania, unless Titania had lost its abilities). Otharri, Suns' Glory keeps experience counters
  in `C5bStateV1::experience` and makes its Rebel tokens tapped and attacking.

C5c:

- Sunfall exiles every creature as one batch and incubates for the number that left the
  battlefield. Recurring Nightmare's return to its owner's hand is a cost
  (`CostComponent::ReturnSelfToOwnersHandV1`); both costs are always paid, so the creature it
  sacrifices is another creature.
- Corpse Dance uses the kicker slot for buyback: a paid cast marks the resolving spell, which goes
  to its owner's hand instead of the graveyard, and the returned creature's exile at the next end
  step is the module's own delayed trigger.
- Necromancy records a cast at a time a sorcery could not be cast and is sacrificed at the next
  cleanup step. Once its entry trigger has resolved it is an Aura, in its subtypes
  (`is_necromancy_aura`) and for state-based actions (`invalid_necromancy_aura`).
- Aang's Iceberg exiles up to one other nonland permanent until it leaves the battlefield;
  waterbend is four activated abilities, one for each number of permanents tapped to help pay.
  Shifting Woodland becomes a copy of a permanent card in its controller's graveyard through wave
  E7a's `become_copy`, ended at cleanup.

C5d:

- Balance is three leaves in printed order (lands, cards in hand, creatures). Each counts anew,
  lets every player with more than the fewest choose what to keep (active player first, the hand
  choice private to its chooser) and removes the rest of both players' cards in one batch.
- Council's Judgment is a series of votes (`C5dChoiceV1::VoteV1`, the caster first) and one exile
  of every permanent with the most votes. It does not target.
- Palantir of Orthanc keeps its influence counters in a ledger. The opponent chooses between its
  controller drawing a card and its controller milling X cards with life loss equal to their total
  mana value. Proft's Eidetic Memory removes the hand limit and reads the cards drawn this turn
  when combat begins and again as its trigger resolves.
- Fractured Identity exiles its target and gives each other player a token copy made from the
  permanent's copiable values as it last existed; an Aura copy asks its controller what it
  enchants.
- Memory Jar exiles both hands face down, visible only to their owners (foretell's hidden exile),
  and returns them at the beginning of the next end step even when the Jar has left.

Keen-Eyed Curator completes Legacy Selesnya Depths' 75, which joins `PLAYABLE_75` with a seeded
best-of-three test against Dimir Tempo.

### C6: discard, exile and graveyard creatures, and planeswalkers

Wave C6 adds 18 cards and two tokens, raising the cube to 483 of 540 Full. Its three sub-modules
chain after C5d: C6a (attack, discard and exile trigger creatures, `eternal_cube_c6a_v1`), C6b
(discard, graveyard and death-copy creatures, `eternal_cube_c6b_v1`) and C6c (six planeswalkers,
`eternal_cube_c6c_v1`), the new tail. The card code and tests were written by GPT-6 Astra and
checked by compiling and running them; see the pull request for the review.

- C6a: Ivora, Insatiable Heir; Gau, Feral Youth; Laelia, the Blade Reforged; Fallen Shinobi;
  Generous Plunderer; Gut, True Soul Zealot.
- C6b: Seasoned Cryomancer; Seasoned Pyromancer (1/1 red Elemental token); Sphinx of False
  Conclusions; Night Nurse, Healer of Heroes; Six; Ursine Monstrosity.
- C6c: Jace, the Mind Sculptor; Karn, Scion of Urza; Narset, Parter of Veils; Teferi, Hero of
  Dominaria; The Wandering Emperor; Garruk, Curse Breaker (4/4 Beast token).

Engine changes shared with other cards:

- A land played from exile under a play permission enters under the player who played it when
  another player owns it (rule 305.2). Dauthi Voidwalker's permission had the same defect.
- In the eternal build an effect that puts a permanent onto the battlefield with X counters does
  so as one entry, so entry observers (Garruk's threshold) see the counters.
- In the eternal build a "pick from among them" choice with nothing to take is skipped, as
  Recruitment Officer's is.
- New subtypes Doctor, Narset and Garruk.

Ten cards stay out, each for a stated missing piece:

- Headliner Scarlett and Gandalf, Goblins' Bane are Partial: a face-down exiled card's play
  permission is public (`exile_play_permissions_public_v2` shows Play or Cast), which reveals
  whether it is a land.
- Metamorphosis Fanatic is Partial: its return bypasses Phyrexian Metamorph's copy choice, and
  the lifelink counter is placed after the creature enters.
- Inti, Seneschal of the Sun (several callers commit a multi-card discard one card at a time);
  Black Widow, Super Spy (spell-scoped mana of any type); Malcolm, Alluring Scoundrel (a free cast
  of the exact discarded card during resolution); Vaultborn Tyrant (a death copy that keeps an
  added artifact type); Pyrogoyf (damage by each entering creature as it last existed); Saheeli,
  Sublime Artificer (full copiable values for a token that becomes a copy); Chandra, Torch of
  Defiance (casting an exiled card for its mana cost).

### C7: partial promotions, extended mana, evoke and linked durations

Wave C7 adds 21 cards (promoting all four Partial cube cards and adding 17 missing cards), raising
the cube to 504 of 540 Full with zero Partial cards remaining. Its three sub-modules chain after
Pauper field wave Pf1c: C7a (`eternal_cube_c7a_v1`), C7b (`eternal_cube_c7b_v1`) and C7c
(`eternal_cube_c7c_v1`), the new tail.

- C7a: Hullbreacher (Partial to Full), Headliner Scarlett (Partial to Full), Gandalf, Goblins' Bane
  (Partial to Full), Metamorphosis Fanatic (Partial to Full), Inti, Seneschal of the Sun, Malcolm,
  Alluring Scoundrel, Chandra, Torch of Defiance, plus the Brain Freeze graveyard Storm fix
  (issue #710).
- C7b: Orcish Lumberjack, Urza, Lord High Artificer, Vivi Ornitier, Black Widow, Super Spy,
  Soul-Scar Mage, Questing Beast, Palace Jailer.
- C7c: Vibrance, Wistfulness, Tidehollow Sculler, The Wondrous Wasp, Woodfall Primus, Sanctum
  Lurker, Guardian Scalelord.

Engine changes shared with other cards:

- Storm producing casts now accept genuine non-hand routes (Flashback, Escape, graveyard/exile
  permissions, Adventure, Plot, Madness) matching their finalized cast method, and
  `validate_spell_sourced_trigger` rejects bare `MaterializeStormCopies` without recursing.
- Draw-step extra draws (Quantum Riddler) now run through the resumable replacement path so Jace
  and Hullbreacher offer their choice after the exempt first draw; twelve Eternal draw leaves and
  `RingLootV1` are included in the draw-replacement origin audit. Promoting Hullbreacher brings
  `vintage-paradoxical-outcome` and `vintage-rug-control` into `PLAYABLE_75` (136 decks).
- `rl::exile_play_permissions_public_v2` takes the acting observer and projects concealed face-down
  exile permissions neutrally as `Play` to non-lookers, preserving opponent observation
  indistinguishability for Headliner Scarlett and Flameshape; `PlayPermissionExpiry::AsLongAsExiled`
  supports unbounded exile permissions and `PlayPermission::any_mana_type` adds spell-scoped
  any-type mana spending (Black Widow).
- Multi-card discard callers (cleanup, Time Stop cleanup, Breakthrough, Cabal Therapy, Verdict,
  `DiscardUpToThenDraw`, and discard cost components) preserve batch boundaries for Inti.
- Metamorphosis Fanatic's return offers a trigger-owned Phyrexian Metamorph as-enters copy choice
  and applies the lifelink counter as the creature enters.
- Extended mana ability costs and dynamic outputs (`TapSelfSacrificeControlledWithSubtypeV1`,
  `TapUntappedControlledArtifactV1`, `NoneOwnTurnOnlyV1`, `SourcePowerAnyCombinationV1`),
  noncombat damage-to-`-1/-1`-counters replacement (Soul-Scar Mage), combat damage cannot be
  prevented static (Questing Beast), monarch-change release hook (Palace Jailer), per-color cast
  mana tracking (Vibrance, Wistfulness), linked battlefield ability loss (The Wondrous Wasp),
  CR 704.5q `+1/+1`/`-1/-1` counter cancellation after death SBAs (Woodfall Primus Persist),
  planeswalker 0-loyalty SBA exemption and granted loyalty ability (Sanctum Lurker), Backup 1
  granted attack triggers (Guardian Scalelord), and `Subtype::Spy` (stable id 750).

### C8: adventure, DFCs, prepare, copies, bestow and library triggers

Wave C8 adds 19 cards (plus `Regrowth`, `Green Insect Token`, and `Wan Shi Tong Spirit Token`),
raising the cube to 523 of 540 Full (0 Partial, 17 Missing). Its three sub-modules chain after
wave C7c: C8a (`eternal_cube_c8a_v1`), C8b (`eternal_cube_c8b_v1`) and C8c (`eternal_cube_c8c_v1`),
the new tail.

- C8a: Bonecrusher Giant (Stomp Adventure), Concealing Curtains (Revealing Eye), Jace, Vryn's
  Prodigy (Jace, Telepath Unbound), Jennifer Walters (The Sensational She-Hulk), Emeritus of
  Abundance (Regrowth prepare spell), Emeritus of Ideation (Ancestral Recall prepare spell).
- C8b: Phantasmal Image, Superior Spider-Man, Vaultborn Tyrant, Saheeli, Sublime Artificer,
  Springheart Nantuko (Green Insect Token), Detective's Phoenix.
- C8c: Pyrogoyf, Elite Spellbinder, Wan Shi Tong, All-Knowing (Wan Shi Tong Spirit Token),
  Wan Shi Tong, Librarian, Thieving Skydiver, Zirda, the Dawnwaker, Absorbing Man.

Engine changes shared with other cards:

- Prepare generalization (`eternal_vintage_e7b_v1`) now maps multiple prepared creatures to their
  prepare spells while keeping standalone `Ancestral Recall` untouched; `StandardTargetV1` adds
  `CardInOwnGraveyardV1`, `ControlledArtifactThenAnotherControlledArtifactOrCreatureV1`, and
  `C8cV1(C8cTargetV1)` at the end of the enum.
- As-enters copy exceptions and temporary copy effects cover Illusion + becomes-target sacrifice
  (Phantasmal Image), graveyard Mind Swap with Layer 1 4/4 name/subtype overrides and reflexive
  exile (Superior Spider-Man), nontoken dies artifact token copy (Vaultborn Tyrant), until-EOT
  artifact copy (Saheeli), and until-your-next-turn 4/4 legendary Human Villain Vigilance copy
  (Absorbing Man).
- Non-X Bestow support adds graveyard Bestow and Collect Evidence 6 excluding the cast spell
  (Detective's Phoenix), attached-host optional `{1}{G}` copy landfall (Springheart Nantuko), and
  Bestow Enchantment-Aura spell types on the stack.
- Extended spell/activation mechanics add Kicker `{X}` with `X >= 1` (Thieving Skydiver),
  non-mana activated-ability `{2}` reduction floored at 1 mana plus companion validation (Zirda),
  per-exile-incarnation `+{2}` cast tax (Elite Spellbinder), entering-creature damage source LKI
  (Pyrogoyf), batched card-to-library triggers and opponent library-search hooks across search
  sites (both Wan Shi Tong printings), and `Subtype::{Fox = 760, Gamma = 761, Saheeli = 762}`.

### C9: final Vintage Cube completion (540 of 540 Full)

Wave C9 adds the final 17 Vintage Cube cards (plus `Black Green Insect Token`), completing MTGO
Vintage Cube (2026-10-07) coverage at 540 of 540 Full (0 Partial, 0 FDN only, 0 Missing). Its
three sub-modules chain after wave C8c: C9a (`eternal_cube_c9a_v1`), C9b (`eternal_cube_c9b_v1`)
and C9c (`eternal_cube_c9c_v1`), the new tail.

- C9a: Aang, Swift Savior (Aang and La, Ocean's Fury), Badgermole Cub, Batroc the Leaper,
  Blightsteel Colossus, Crabomination, Fear of Missing Out.
- C9b: Figure of Destiny, Figure of Fable, Hexdrinker, Nadu, Winged Wisdom, Serra Paragon,
  Swift Reconfiguration.
- C9c: Elspeth, Storm Slayer, Grist, the Hunger Tide (Black Green Insect Token), Nissa, Who
  Shakes the World, Tamiyo, Collector of Tales, Through the Breach.

Engine changes shared with other cards:

- New keywords, subtypes and target/choice variants: `Keywords::INFECT` (`1 << 20`, CR 702.90
  combat and noncombat poison/counter damage), `Subtype::{Badger = 770, Mole = 771, Elspeth = 772,
  Grist = 773, Nissa = 774}`, `StandardTargetV1::{C9aV1, C9cV1}`, and `E3ChoiceKindV1::{C9aV1, C9cV1}`.
- C9a mechanics add airbend exile with permanent `{2}` alt-cost permission and Waterbend `{8}`
  transform (Aang, Swift Savior), permanent 0/0 earthbend animation with delayed graveyard/exile
  return and creature-mana triggered `{G}` (Badgermole Cub), Multikicker `{2}` with LKI batch
  damage (Batroc the Leaper), reveal-and-shuffle graveyard replacement from anywhere (Blightsteel
  Colossus), Emerge from artifact `{5}{B}{B}` and random 3-zone exile free cast (Crabomination),
  and Delirium first-attack extra combat phases at `Step::EndCombat` (Fear of Missing Out).
- C9b mechanics add timestamped hybrid class/PT/keyword forms and dynamic protection from
  opponents (Figure of Destiny, Figure of Fable), sorcery-speed Level Up counters with static
  level bands and protection from instants/everything (Hexdrinker), per-incarnation twice-per-turn
  targeting grants (Nadu, Winged Wisdom), shared once-per-turn graveyard land/MV<=3 permanent
  permissions with granted dies-exile-gain-2 triggers (Serra Paragon), and Layer 4/6 Vehicle
  conversion with granted Crew 5 and combat removal on attachment (Swift Reconfiguration).
- C9c mechanics add permanent token-doubling replacement (`2^n`, Elspeth, Storm Slayer), CR 604.3
  non-battlefield 1/1 Insect Creature CDA across all non-battlefield queries (Grist, the Hunger
  Tide), Forest triggered mana and permanent 0/0 Elemental land animation plus indestructible
  lands emblem (Nissa, Who Shakes the World), opponent-effect discard/sacrifice shield (Tamiyo,
  Collector of Tales), and Through the Breach hand-to-battlefield haste/end-step-sacrifice plus
  generalized Splice onto Arcane `{2}{R}{R}`.

## Eternal rules precision closeout (#717)

This records the finite [rules review checklist](https://github.com/jackmaiorino/mtg-kernel/issues/717)
against main at `e32ed55cf`, including the named C5 and C6 findings in its comments. The rules limits below are based on current source and the named review evidence. Card tiers and
registered deck coverage follow the existing catalog. Draw-owner work outside this finite list remains
tracked in #365.

### Corrections on main

- [#756](https://github.com/jackmaiorino/mtg-kernel/pull/756) stops a plain or resumable effect program
  after a draw wins the game. It also decides name-keyed graveyard replacements before a zone-move
  batch begins, including effect batches, state-based death groups and multi-permanent sacrifice
  costs. The separately committed each-player sacrifices and simultaneous-entry limits are below.
- The same change skips the shuffle when an optional search is declined, requires a find in a
  nonempty library for an unrestricted search, and prevents a cascade Adventure cast whose chosen
  spell fails the mana-value bound. It suppresses printed land-entry tap rules under the Moon effects
  and reads effective types for the external enters-tapped effects. It permits multikicker, replicate
  and splice on a free cast, separates saddle from Pilot-assisted crew, and applies floored activation
  reductions to the total after cost increases.
- [#778](https://github.com/jackmaiorino/mtg-kernel/pull/778), integrated by
  [#784](https://github.com/jackmaiorino/mtg-kernel/pull/784), orders Wheel of Fortune, Time Spiral
  and Faerie Mastermind's two draws active-player first. It exposes the competing replacement choice
  on Occult Epiphany's leaf-staged draws and across structural choices, and lets the may-discard-then-draw
  leaf offer dredge. The generic choice path covers a definition-owned draw of Palantir of Orthanc's
  draw branch by source inspection. The review exercised Smuggler's Copter as the structural choice
  witness. Memory Jar's separate program and the nested Quantum Riddler case remain below.
- [#780](https://github.com/jackmaiorino/mtg-kernel/pull/780), integrated by #784, orders
  the listed static keyword grants, animation keywords and protection records against ability
  removal by timestamp. Creeping Tar Pit's resolved blocking restriction still applies because
  that restriction is a rule effect of its resolution. The aggregate keyword query has its own
  remaining discrepancy.
- [#777](https://github.com/jackmaiorino/mtg-kernel/pull/777), integrated by #784, records
  Currency Converter and Staff of the Storyteller at their triggering events. It keeps the exile
  link to a departed Converter, applies the applicable counter replacements to the reported counter
  cost and charge-counter leaf, and accounts for sunburst when a cast copy spell enters as a copy.
  A second token-creation instruction can still be coalesced into the first trigger.
- [#764](https://github.com/jackmaiorino/mtg-kernel/pull/764), integrated by #784, retains later
  added basic land types under a land-type setter by timestamp. Its regression suite checks
  Navigator's Compass before and after Spreading Seas and both manual and planned mana.
  It also removes the printed-color shortcut when printed abilities are off, covering the
  reported Urborg, Yavimaya, Navigator's Compass and Petrified Hamlet omissions.
- [#781](https://github.com/jackmaiorino/mtg-kernel/pull/781), integrated by #784, keeps the
  printed Hickory Woodlot and Sandstone Needle counter and sacrifice rules from applying to
  a mana ability supplied by a land-type setter when printed abilities are off. Its Moon
  tests cover the Woodlot by hand, including the zero-counter case. The normal printed
  activation test covers Sandstone Needle as well. The narrower gaps below remain.

### Casting, draws and copy effects

- **Flashback.** The single flashback cost selected by `spell_costs_v1::flashback_cost_v1` takes
  the printed cost before a granted cost. A grant from Flashback or Snapcaster Mage therefore
  offers no second price for Lingering Souls.
- **Additional costs under another permission.** Bitter Triumph's registered cast still treats
  the 3-life choice as an alternative cost, so the caster cannot choose it while casting for
  granted flashback or a free cast. See [Choice between additional costs](#choice-between-additional-costs-715)
  for the actor-contract scope and the different treatment of Bone Shards and Demand Answers.
  The #858 casting changes let Six or Wrenn's emblem combine retrace's land discard with eligible
  object payments, including Abhorrent Oculus's graveyard exile under Six and Force of Will's
  pitch cost under Wrenn's emblem. The #786 guard still withholds retrace with delve, including
  Gurmag Angler. Avatar of Woe keeps its corrected graveyard discount.
- **Divided damage.** Fire Covenant, Fire and Fury store one pick per point. A spell directing
  multiple picks at one object still has multiple entries, so the single-target Misdirection
  check can reject such a Fire Covenant or Fire. Fury uses the same allocation for a triggered
  ability. Fire Covenant also caps the allocation at 64 picks.
- **Lurrus.** `lurrus_card` checks the printed permanent definition's mana value. It has no
  selected X or Adventure-face input. A permanent card with X is eligible as though X were
  zero, and a graveyard cast of an Adventure half may consume the permission based on the
  permanent card. The latter is the reported route, unverified by a paired cast witness.
- **Draw order and ownership.** `memory_jar` still draws for its controller before the other
  player even when activated out of turn. The program stops between the draws if a draw won the
  game. #778 fixes paid-choice dredge and choice-origin discovery, but Quantum Riddler's
  extra draw can still be lost when dredge replaces the first draw of a nested instruction
  such as Skullclamp, Glimmer Lens, Smuggler's Copter or Proft's Eidetic Memory.
  The owned-draw journal does not take ownership of that sub-instruction.
- **Temporary and death copies.** A permanent has one live copy record. If Shifting Woodland
  copies Thespian's Stage and then uses Stage's ability, the later copy can be cleared when
  Woodland's timed copy expires. Sphinx of False Conclusions combines Wurmcoil Engine's death condition with Homunculus Horde's
  token-copy operation. The copy operation retains the departed permanent's definition but
  can drop copy-effect additions such as Metamorph's artifact type. Vaultborn Tyrant
  depends on the missing values and was withheld from C6. This differs from the reported
  last-known *power* gap for Phyrexian Metamorph copying Ouroboroid, where the normal
  source-power capture can miss the copied permanent. The latter remains a review case,
  without a targeted departure replay.
- **Aura entry and emblems.** Aang's Iceberg's linked return bypasses the choice of what a
  returning Aura enchants. Banishing Light has a specialized return path. An Animate Dead
  token from Fractured Identity goes through battlefield attachment selection and
  cannot select its creature card in the graveyard. Targeted Tezzeret and Teferi emblems
  use the planeswalker's source characteristics for protection checks, so targets protected
  from the maker's colors can be excluded.

### Lands, mana and continuous effects

- **Land-type dependencies.** #764 orders the listed type additions relative to setters by
  timestamp. It has no layer-4 dependency resolution between setters. It also cannot recover
  the real order of a Navigator's Compass record saved without a timestamp. The older record
  reads as timestamp zero. This is distinct from the corrected granted-color case.
- **Land plays.** Fastbond can waive the ordinary allowance, but the serialized
  `lands_played_this_turn` remains eight bits and rejects play number 256. The effect-resolution
  route used by Collector's Cage and Shelldock Isle admits only an unused first land
  play and does not choose the land face of a modal double-faced card. The graveyard land-play
  candidates of Mole Man, Icetill Explorer and Crucible of Worlds also use the registered front
  face. C6's change to control of a land played from someone else's exile does not change these
  allowance or face checks.
- **Battlefield land predicates.** Several readers use the registered definition rather than
  the battlefield face. A modal double-faced permanent showing its land face can be missed by
  a land sacrifice cost, land count or land-departure condition, as reported for Baloth Prime
  and Titania, Protector of Argoth. This is a battlefield lookup separate from playing a land
  face from the graveyard.
- **Finite X and arithmetic.** Candelabra of Tawnos and Blast Zone enumerate X, ending at 8
  and 7 respectively. The engine also has bounded 32-bit counter and characteristic arithmetic,
  which can halt when the computed value leaves its range. The C4 review identified unbounded
  doubling by Bristly Bill and repeated Ouroboroid combats as boundary cases. No exact number
  of iterations is assumed because it depends on the starting values.
- **Mana pool.** In the fixed-color path, checking every unit against the original pool can admit
  repeated same-color outputs that do not fit together in the eight-bit pool. The C5 review
  cited four green from Fanatic of Rhonas at 252 and two colorless from Sol Ring at 254.
  These are boundary examples for the multi-mana checks, without evidence of a registered
  deck reaching either pool balance.
- **Restricted mana.** The existing Powerstone noncast payment is specific
  to that restriction. The reviewed missing payments include Eldrazi Temple's activated-ability
  clause, mana-ability costs paid with Gwenna or Secluded Courtyard, Chandra's noncreature-spell
  mana in the total planner, and Mishra's Workshop for an artifact miracle cost.
- **Depletion lands.** `mana_ability_blocked` and `after_tapped_for_mana` now require the
  printed abilities to be active. When they are active, those checks still identify the
  source card instead of the particular mana ability used. They can block or consume depletion
  for a granted tap ability. Entry counters are still initialized by name under an active Moon.
  The reported difference between automatic planning and the castable list at zero counters
  lacks a matching automatic-payment regression. The common printed-activation test covers
  Sandstone Needle, while the new Moon tests exercise Woodlot.
- **Keyword masks.** `has_effective_keyword` sees the Eternal `conditional_self_keywords`
  helper, including Dragon's Rage Channeler's delirium flying. The aggregate
  `effective_keywords` path has specific conditional grants but does not call that full helper.
  The two readers can therefore disagree. The specific C5a menacing and trampling keywords
  are present in both paths.

### Choices, events and cleanup

- **Simultaneous entry choices.** When entries have as-enters choices in more than one module,
  the engine drains the choice handlers in module order; it does not order the choices by active
  player and then nonactive player. Veteran Explorer has a separate two-search order in
  `explorer_dies` that still asks its controller first.
- **Simultaneous entry replacements.** External static tap requirements
  (Archon of Emeria, Root Maze, Spider-Woman) read the live battlefield for a later batch
  member. A static source that entered earlier can tap a later creature, land or artifact in
  the same entry batch. The effective-type fix in #756 does not take a pre-entry snapshot.
- **Printed entry hooks and controller.** The shared printed "enters tapped unless" test
  receives the permanent's owner rather than the player it is entering under. Outside the
  existing Moon suppression, the printed tapped flag and several earlier entry-counter hooks
  do not check for ability removal on entry. Baloth Prime guards its stun counters
  against Dress Down and still uses the printed tapped flag.
- **Separate sacrifices and remembered control.** Innocent Blood and Accursed Marauder
  resolve each player's sacrifice separately, so removing a Dauthi Voidwalker first can leave
  the other creature unexiled. The batch semantics for multi-permanent costs do not cover
  these effect choices. Titania's simultaneous-departure look-back also has an owner-based
  fallback when a watched land leaves with Titania under a different player's control.
  That can omit its trigger. A Bargain or Casualty payment that ends in a library is rejected
  by `validate_optional_additional_paid_refs`, which permits Graveyard or Exile for the
  reported sacrifice receipt. Darksteel Colossus and Wheel of Sun and Moon were the review
  examples. The C5 review found no registered deck that reaches the library-destination case.
- **Trigger counts and attack destinations.** Staff triggers once when a trigger collection has
  one or more qualifying creature-token creations, even if Ocelot Pride with the city's blessing
  created tokens in two separate instructions. A token created tapped and attacking by Otharri,
  Adeline or Gut is assigned to the defending player. The controller gets no choice of another
  legal attack destination, such as a defending planeswalker.
- **Cleanup.** Veil of Summer's and Seasoned Dungeoneer's turn-keyed effects can persist into a
  cleanup priority window. They remain tied to the old turn until the turn changes. The engine
  repeats cleanup for explicitly handled cases. A Necromancy cast at cleanup priority can miss
  its required subsequent cleanup sacrifice because `begin_cleanup` is not called again.
- **Simultaneous state-based actions.** Completed Sagas take a separate state-based
  sweep. The #768 review found that the
  donor audit can see an intermediate graveyard top, name-keyed replacement decisions do not
  share a simultaneous batch with other state-based deaths, the owner's order for simultaneous
  graveyard placement does not cover the Saga, and the sweep does not record the sacrifice
  event. The review's proposed repair is one simultaneous state-based batch.

[s1-draw-native]: https://github.com/jackmaiorino/mtg-kernel/actions/runs/44686851543/job/136123153784
