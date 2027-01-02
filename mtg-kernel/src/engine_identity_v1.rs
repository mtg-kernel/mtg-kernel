//! The engine a build runs, as training records report it (mtg-kernel#921).
//!
//! A rules correction can change model inputs without changing any feature
//! contract or encoding digest, so a run's records name the engine that wrote
//! them: the build's Git commit, the tracked-tree SHA-256 that `build.rs`
//! embeds for it, whether the build's worktree was clean, and
//! [`ENGINE_RULES_VERSION_V1`].
//!
//! The identity is provenance only. It never enters a state digest, an
//! after-state hash, a model or inference identity, a checkpoint or any
//! update receipt, and nothing refuses on it. Its field names reuse the build
//! provenance names run manifests already carry (`git_commit`,
//! `tracked_tree_sha256`).

use serde_json::{json, Value};

/// The engine's game-rules version. Bump it in the same change as any rules
/// correction that can change play, menus or an encoded value for some game
/// state, even when every feature digest stays the same.
///
/// 105 lets more cards copy a creature that is face down through manifest or
/// morph: a Phyrexian Metamorph that was cast, Fractured Identity, Saheeli,
/// Sublime Artificer, Springheart Nantuko, Reflection of Kiki-Jiki and Blue
/// Sun's Twilight. The copy is a face-up 2/2 creature without a name, as with
/// Phantasmal Image since 102. Before, Saheeli did nothing, Nantuko made an
/// Insect, and the game stopped with the other four. In the Standard build
/// Reflection of Kiki-Jiki and Blue Sun's Twilight also copy a disguised
/// creature, and the copy has its ward {2}. If Doubling Season makes more than
/// one such token, not all of them have it. Otherwise a disguised creature
/// still can't be copied. Three Steps Ahead, Mockingbird and a Metamorph that
/// Metamorphosis Fanatic returns still can't copy a creature that is face down
/// (#1676, #1677). Builds with the card Nameless Metamorph Copy are as before:
/// there both kinds of Metamorph copy any face-down creature, and the copy of a
/// disguised one has no ward.
///
/// 104 corrects borrowed mana abilities, copies and permanents that enter
/// together. If a creature is tapped for mana with an ability that it has from
/// Agatha's Soul Cauldron, whatever adds mana to that tap now does so, such as
/// Badgermole Cub. The tap isn't offered if the mana pool has no room for all
/// of it. So a tap that is borrowed from Forbidden Orchard gives the opponent a
/// Spirit. Gwenna, Eyes of Gaea and a creature that has her ability from the
/// Cauldron still get nothing extra (#1768 in part). If Absorbing Man copies a
/// land that Thespian's Stage has become, he also has the ability that the
/// Stage kept (#1557). Spider-Woman, Stunning Savior, Archon of Emeria and Root
/// Maze tap only what enters after them, not what enters together with them,
/// for example through Exhume. If one of them leaves at that moment, it still
/// taps what enters. In builds with the December cards, a Mockingbird that
/// enters as a copy together with Root Maze or Archon of Emeria can still be
/// tapped (#1756). A Phyrexian Metamorph that wasn't cast can copy a Metamorph
/// that copied nothing. It is a plain Metamorph then and isn't asked again.
/// This game stopped before, and it still stops if the copied card is a
/// Phantasmal Image or Superior Spider-Man that copied nothing (#1766). If
/// Phantasmal Image enters together with other cards, for example through Show
/// and Tell, it can copy only creatures that were there before. If there were
/// none, it isn't asked (#1675). Its question can have fewer answers than
/// before, and their positions change, so recorded answers must not be used
/// again. A game that an older version saved at that question keeps the longer
/// list. An older program refuses a save in which Absorbing Man has the Stage's
/// ability, or in which such an Image still has to choose from the shorter
/// list.
///
/// 103 corrects a dungeon room, chosen card names, payments after a spell was
/// changed, echo, phasing and exported games. Mad Wizard's Lair counts its own
/// ability as a target, so it offers a Stifle or Consign to Memory that was
/// just drawn, and the game no longer stops if another drawn card can be cast
/// too. A game that an older version saved at that question can still stop
/// (#1801 in part). Disruptor Flute and Anointed Peacekeeper can also name the
/// back of a double-faced card, such as Tamiyo, Seasoned Scholar. Petrified
/// Hamlet can name a back that is a land, such as Soporific Springs, and
/// Phyrexian Revoker a nonland back that Pithing Needle offers. A permanent
/// that enters as a copy of one of them can still offer front names only. An
/// older program refuses a save in which a back was named (#1828 in part). The
/// number of answers at all these questions can differ from before, so recorded
/// answers must not be used again. After Commandeer took a spell, its new
/// controller is asked to pay for a Flusterstorm or Spell Pierce that targets
/// it. A ward such as that of Kappa Cannoneer or Sedgemoor Witch still asks the
/// player who cast the spell, also if Commandeer or Misdirection changed the
/// spell while the ward waited. These games stopped before (#1346). Black Vise
/// keeps its chosen player and Phyrexian Processor the life that was paid for
/// it when they phase out and in again, for example through Vision Charm (#1573
/// in part). Multani's Acolyte, Yavimaya Granger and Deranged Hermit owe echo
/// at the next upkeep of a player who gained control of them, even if echo was
/// paid before (#1607). Their echo can still be paid after the creature has
/// left, for example to Wirewood Symbiote, and declining it doesn't touch the
/// creature if it has come back since (#1679 in part). The rest is about
/// exported games. If a cast was taken back and a card of that name leaves the
/// hand later, an export that is made with a reveal transcript no longer shows
/// which of two equal cards it was: it is refused for both, for the rest of the
/// game (#1750 in part). In export versions 2 to 4, the waiting draw of Curie,
/// Emergent Intelligence survives her removal, a Circle of Protection still
/// prevents damage from the permanent that the chosen spell became (#1770 in
/// part), Show and Tell and Reanimate can be exported while the first Phyrexian
/// Metamorph asks what to copy (#1728 and #1729 in part), and so can games with
/// seven more records of Standard cards, such as the last charge of Reckoner
/// Bankbuster (#1732 in part).
///
/// 102 corrects land types, echo, copies of face-down creatures, deaths that
/// happen together and exported games. Magus of the Moon and Harbinger of
/// the Seas still set the types of nonbasic lands after they have lost their
/// own abilities, for example to Dress Down or as an Elk of Oko, Thief of
/// Crowns. A land that loses all abilities keeps a type that was set but
/// can't tap for its mana, such as Dryad Arbor under a Moon or an animated
/// Multiversal Passage, both beside Dress Down. Valgavoth's Lair that entered
/// under such a creature, which was cast, no longer asks for a color as soon as
/// the creature loses its abilities, but it can still ask later, for example
/// when the creature leaves (#1451 in part). If echo can be paid only with mana
/// that deals damage to the player, the player is asked which permanent to tap
/// for it, with sacrificing as the last answer, and can still decline after
/// each tap. Multani's Acolyte with a Forest and a Yavimaya Coast is an
/// example. Where that question is asked, the first answer now means a tap and
/// not "pay", so recorded answers must not be used again. A game saved at the
/// old question on such a board is refused, and so are its player exports. The
/// Premodern line server names its profile v2 and refuses v1 (#1793 in part).
/// Phantasmal Image can copy a creature that is face down through manifest or
/// morph, and so can a Phyrexian Metamorph that wasn't cast. The copy is a
/// face-up 2/2 creature without a name: Pithing Needle can't name "Face-down
/// creature", and views show an empty name. Player exports are refused after
/// such a Metamorph copied one (#1676 in part, #1677 in part). If permanents
/// leave together because of state-based actions, it is settled before the
/// first one leaves which of them still have their abilities: a creature that
/// Tishana's Tidebinder had stripped of its abilities doesn't trigger if both
/// die together (#1796). If Cloak and Dagger, Entwined, Brutal Cathar or
/// Lagrella, the Magpie dies while it holds Meddling Mage in exile, the other
/// creatures that die with it still die, and the game goes on after the name is
/// chosen. If a player loses in the same check, the game ends without that
/// question. A game saved at another entry question, in a check in which a
/// player also loses, can be refused if a permanent holds the Mage (#1945 in
/// part). The rest is about exported games. A cast that was taken back is no
/// longer confused with a card that the opponent only revealed, for example to
/// Duress, so two Pithing Needles stay alike in more exports, and where they
/// can't, the export is refused (#1750 in part). A trigger of Halana and Alena
/// that isn't on the stack yet also keeps their last power (#1770 in part).
///
/// 101 corrects costs, targets, double-faced cards, Mox Diamond and exported
/// games. Casualty, bargain and blight accept each payment that the game
/// offers, such as an animated land, a crewed Vehicle, a face-down permanent,
/// an opponent's permanent that the player controls, a copy of a token, a card
/// that an Enduring trigger returned as an enchantment, or Blightsteel Colossus
/// (#1621, #1645, #1646, #1654, #1664). The payment also holds after Commandeer
/// took the spell (#1655). A casualty or replicate trigger copies the spell as
/// it last was, for the player who cast it, also if Commandeer or Misdirection
/// changed the spell while the trigger waited (#1694). Only a permanent that is
/// a land at that moment can be sacrificed as a land: no face-down card, Elk or
/// Vehicle that isn't a land, but the land side of a double-faced card (#1738
/// in part, #1779). Baloth Prime and Heaped Harvest judge the permanent that
/// was sacrificed, not the front of its card (#1633, #1760 in part). The ward
/// that Hexing Squelcher gave resolves after the last Squelcher has left
/// (#1604), and a spell or ability can target a token copy of Sage of the Skies
/// with a granted ward (#1696). The answers to a ward payment and to an
/// ability's own choices no longer show where its source went (#1604, #1687 in
/// part). Subterranean Schooner's attack trigger takes its target, and the
/// creature explores (#1735). The player who activated an ability stays its
/// controller for its targets, also if its source is stolen, sacrificed or
/// taken back, such as a Map (#1771). If a spell that Commandeer takes has no
/// legal new target, nobody is asked and it keeps the one it has, and it gets
/// the same target twice only in rare cases (#1353 in part). Two spells that
/// target each other no longer stop the game, and Misdirection can turn a spell
/// such as Counterspell to itself (#1346 in part). If Curie, Emergent
/// Intelligence phases out while her draw waits, the draw uses the base power
/// she had (#1614). The -10 that Avatar of Burgeoning Echoes gives a
/// planeswalker on the back of a card resolves (#1826 in part). The land side
/// of a double-faced card enters untapped and without a question under Blood
/// Moon, Magus of the Moon, Harbinger of the Seas and Alpine Moon (#1752).
/// Ajani, Nacatl Pariah no longer asks for a Cat card that died without being a
/// creature, and Titania, Protector of Argoth makes an Elemental for a land
/// side that dies (#1823 in part). Mox Diamond asks for a land before entry.
/// Without a discard it goes straight to the graveyard (#1764 in part).
/// A Mox put onto the battlefield from a library by Tinker, Urza's Saga
/// or another effect still enters and leaves if the player declines.
/// Token copies can still ask after entry, as can a Mox that became a
/// creature and returns from Palace Jailer or Parallax Wave. Returns from
/// Banishing Light or Pinnacle Starcage also ask after entry, including when
/// several permanents leave together. A human player gets a text for Liliana
/// of the Veil's piles, discover, hideaway and
/// The Irencrag (#1790, #1803). At a question in the middle of a spell's
/// payment, builds with the December cards show both players its targets, mode,
/// X and kicker (#1837 in part). Etali, Primal Conqueror offers a card such as
/// Stifle that can target only Etali's own ability (#1801 in part). Pithing
/// Needle can name the back of a double-faced card in a public zone (#1828 in
/// part). If Karn, the Great Creator, an emblem of Tezzeret, Cruel Captain or
/// The Fantasticar's own ability animates a permanent under Swift
/// Reconfiguration, it is a creature (#1821). Valgavoth's Lair no longer asks
/// for a color when a cast Blood Moon, Magus of the Moon or Harbinger of the
/// Seas leaves (#1449 in part). In Standard, a token that copies a token of
/// Reflection of Kiki-Jiki has haste (#1609). Unlicensed Hearse keeps its
/// exiled cards and Invasion Submersible its exhaust ability's effect through
/// phasing (#1591 in part). The rest is about exported games, mostly in
/// versions 2 to 4. An export keeps the last power of Halana and Alena for
/// their trigger (#1770 in part), the source of each Undercity room (#1838 in
/// part) and the record of a Phyrexian Metamorph that entered without being
/// cast (#1729 in part). A game can be exported after a discard or a card
/// exiled from a hand for a cost (#1730) and after Portent (#1737), and a
/// dredge question keeps its draw linked to the spell or ability that draws
/// (#1737, #1769). So can a game with Class levels, crew, casts with Six, a
/// token of Reflection of Kiki-Jiki or the chapters of Urza's Saga (#1732 in
/// part). An export leaves out old payments, colors, names and choices of a
/// card that the viewer has lost (#1734 in part, #1750 in part), and it keeps
/// the events that the engine hasn't read yet, so waiting triggers and choices
/// survive a load (#1731). It also works after Recurring Nightmare or Oath of
/// Druids returned to a hand while its ability waits, at Show and Tell's choice
/// of a card from the hand (#1728 in part), and after Absorbing Man was
/// sacrificed for his own damage as a copy of Goblin Bombardment (#1733).
/// Player exports refuse while Mox Diamond waits for a land discard before
/// entry (#1764 in part).
///
/// 100 corrects payments, copies, lost abilities and exported games. The
/// corrections that pull request #1918 brought were on main under 99 for a
/// short time before this change. They come first. A correct life payment, such
/// as the one for Fire Covenant, no longer stops the game because of how a
/// Bloodletter of Aclazotz gained or lost its abilities before or after it
/// (#1533). The Wondrous Wasp's effect ends for good when the Wasp phases out
/// (#1502). If a payment made while something resolves uses a Treasure that
/// another source counts, such as Tolarian Academy or Mox Opal, that source is
/// tapped before the Treasure is sacrificed (#1516 in part). Craft and the
/// abilities that exile a permanent in the same way can tap that permanent for
/// mana first, and offer only what leaves the cost payable (#1556). Ramosian
/// Rally and other spells that tap creatures as a cost no longer offer a
/// creature whose mana the rest of the cost needs (#1555). The ability of
/// Bonder's Ornament resolves after the Ornament phased out or became a copy of
/// something else (#1872). A Phyrexian Metamorph that is cast, or that
/// Metamorphosis Fanatic returns, has what an earlier copy effect added to the
/// permanent it copies (#1669). So does a Thespian's Stage that copies such a
/// land (#1858). Stage and the Metamorph that Fanatic returns now also get the
/// haste of Reflection of Kiki-Jiki's token (#1609). The last chapter of a Saga
/// that is a copy leaves a card without a back face in exile, and a token
/// doesn't come back (#1652). A Painter's Servant that was turned face up, or
/// that entered when a Dress Down that was cast was already there, is no longer
/// asked for a color later, and a face-down Dress Down that stays on the
/// battlefield or phased out is no reason to ask either, which would show the
/// hidden card (#1449 in part). Dress Down takes
/// the granted abilities of a face-down creature whatever card it hides
/// (#1506). A creature that can't be blocked this turn stays so when it loses
/// its abilities (#1506). The record of a Viridian Longbow shot no longer shows
/// how many abilities the hidden card of a face-down creature has (#1506).
/// Builds with only the Standard cards also take the keywords of an animated
/// land, such as Restless Reef's deathtouch, after Tishana's Tidebinder
/// (#1840). A later loss of all abilities takes the haste that Anger gives, if
/// the game's history shows the order (#1749 in part). The monarch's creatures
/// can block an Azure Fleet Admiral that is face down or has lost its abilities
/// (#1761). An Aura that Portable Hole, Leyline Binding, Aang's Iceberg or
/// Temporary Lockdown exiled returns attached if there is exactly one thing it
/// can enchant and no color to choose, and stays in exile if there is none
/// (#1864 in part). A creature that Ghost Vacuum returned stays a 1/1 Spirit
/// with flying through phasing (#1591 in part). A manifested Aura card stays on
/// the battlefield face down (#1716 in part). Monstrous Emergence and its copy
/// no longer stop the game when the creature chosen on the battlefield is an
/// animated land (#1699). An exported game no longer stops when Show and Tell
/// or Animate Dead resolves, or after an ability of Recurring Nightmare or
/// Goblin Welder (#1728 in part). Nor does one that was exported while the
/// damage of Minsc & Boo or Goblin Bombardment for a sacrificed creature was
/// waiting (#1769). If the draw after Boo's sacrifice asks about dredge, an
/// export keeps that draw linked to its source, also when Minsc has left
/// (#1769). A game can be exported after Mogg Fanatic was sacrificed for its
/// own damage or Standstill for its trigger (#1733 in part). The other
/// corrections are new with 100. A permanent that was sacrificed face up counts
/// as it last was on the battlefield for Broadside Bombardiers, Oswald
/// Fiddlebender, Repurposing Bay and Reckoner's Bargain: a copy has the mana
/// value that it had as a copy, and Oswald also searches for one that another
/// effect made an artifact (#1622 in part). A token that is a copy of a Saga
/// enters with its first lore counter, so its first chapter triggers (#1725).
/// An animated permanent that Saheeli, Sublime Artificer turns into a copy
/// keeps its animation, and one that Zoetic Glyph enchants keeps the abilities
/// and creature types that the animation gave it (#1663). If a permanent that
/// Saheeli made a copy of Iron Man Armor until end of turn, such as a Sol Ring,
/// animates itself, the animation ends with the turn. Before, it was a creature
/// again without paying when it became such a copy on a later turn (#1663). An
/// animated Iron Man Armor, even one that no copy effect touched, now keeps its
/// bonus for artifacts beside a loss of all abilities that is older than the
/// animation, such as an earlier Dress Down's. It already kept flying (#1663).
/// A face-up creature that loses all abilities to Tishana's Tidebinder, The
/// Wondrous Wasp or Oko, Thief of Crowns also loses ward from an older Hexing
/// Squelcher or Coppercoat Vanguard (#1600 in part).
///
/// 99 corrects eight separate faults. A permanent that was sacrificed face down
/// counts with mana value 0 for Broadside Bombardiers, Oswald Fiddlebender,
/// Repurposing Bay and Reckoner's Bargain. Face up, the card itself still
/// counts, not what it was a copy of, and Oswald still doesn't search if that
/// card is no artifact (#1622 in part). A game saved at a question in the
/// middle of a spell's payment goes on after loading, unless the spell was cast
/// and paid in one step, such as with cascade. Builds with the December cards
/// can show such a question to both players, but not yet if the spell announced
/// something that its row doesn't show, or if the game made one of the spell's
/// choices by itself as it paid (#1837 in part). Effects that untap up to a
/// number of lands, such as Snap, offer what is a land at that moment, not what
/// the front of the card says, and no longer show that a face-down card is a
/// land (#1827 in part). An Eldrazi Scion token offers its mana. If another
/// effect gave a permanent a tap ability beside an ability of its own for the
/// same color, the tap ability makes no mana any more while the permanent is
/// tapped or is a creature that can't tap yet (302.6). The restriction on a
/// card's mana no longer reaches other mana when that card is sacrificed as a
/// copy (#1651). An export keeps the order of every effect timestamp it can
/// recognize, so an imported game no longer takes an older effect for a newer
/// one (#1711). Dominate, Blue Sun's Twilight, Kozilek's Command and March of
/// Otherworldly Light no longer stop the game when their target has phased out
/// (#1787 in part). A face-up creature that loses all abilities also loses ward
/// from an older Hexing Squelcher or Coppercoat Vanguard, if the removal is
/// Unable to Scream, Witness Protection, Dress Down or Azure Beastbinder's and
/// the game is sure that it works and came later (#1600 in part). A human
/// player gets a text for Delver of Secrets, Cleansing Wildfire and miracle,
/// where the menu failed before (#1775 in part).
///
/// 98 corrects lands that change what they are. If a land's own animation
/// resolves after Witness Protection was attached to it, the animation applies
/// in full, but a token and a land for which the game has recorded a copy stay
/// as they were (#1442). The rest is in builds with the Eternal cards. A
/// permanent that is no longer a land, such as Oko's Elk, gets no land type
/// from another effect, so it has no mana from one and pays no cost as one
/// (#1496). What is or was a copy can keep a type that it already had. A land
/// that Swift Reconfiguration made a Vehicle loses the mana of its basic land
/// types and gets no land type from another effect. Such a Vehicle stays as it
/// was if it is a token or a copy, or was a copy, and under Blood Moon or
/// another land type setter if it can have other abilities (#1519 in part).
/// Alpine Moon keeps its chosen name while it is phased out (#1542).
///
/// 97 puts the copy effects on one permanent into their right order and lets a
/// copy have more of what a copy effect added to the original, in builds with
/// the Eternal cards. When one of several copies ends, the newest of the others
/// shows, or the card itself (#1211, #1212, #1215). A copy that Thespian's
/// Stage makes has no end, also when Stage's ability was used under a Shifting
/// Woodland copy or by Absorbing Man, and Woodland's own copy no longer keeps
/// Stage's ability (#1217, #1535). Curie's combat draw belongs to the copy her
/// ability makes, and is no longer lost when that creature leaves or an
/// Assimilation Aegis does (#1213). A newer copy hides what an older one had
/// added: the sacrifice of Phantasmal Image, the artifact type of Phyrexian
/// Metamorph, the 4/4 of Superior Spider-Man and the values of a prototyped
/// Boulderbranch Golem (#1576). Token copies have these additions already as
/// they enter (#1644), and a copy of a changeling with such an addition has
/// every creature type. Most copies of Reflection of Kiki-Jiki's token have its
/// haste (#1609), but not a Metamorph that Metamorphosis Fanatic returns.
/// Reflection's token of a prototyped Golem is prototyped (#1610), and so is
/// Absorbing Man as a copy of one (#1577). A phased-out Golem stays prototyped,
/// and a phased-out Absorbing Man's copy ends on time. A creature cast face
/// down with morph has no ward (#1599), and a copy shows the ward of the card
/// it copies (#1537). A card that is a copy still offers its own creature types
/// for Cavern of Souls, Secluded Courtyard and Shared Triumph (#1310). A
/// permanent that was both an Aegis and an Agatha's Soul Cauldron keeps the
/// cards that each ability exiled apart. Legal games no longer stop when a
/// planeswalker that has used Stage's ability uses the one from Avatar of
/// Burgeoning Echoes, and many no longer do when a returned Metamorph copies a
/// permanent that has several copies, or Springheart Nantuko's token; a few
/// still do (#1766, #1767). Four changes are in Standard builds too. Reflection
/// and Blue Sun's Twilight no longer turn a face-down creature into a token of
/// its hidden card: the game stops there (#1672). Reflection's token has no
/// haste under a newer copy or without its abilities. A token copy of a back
/// face has that face up from the start (#1644). A face-down creature keeps its
/// own ward as a copy. Turned face up, it has the ward of the card it shows
/// then (#1594).
///
/// 96 corrects cards that enter together or as a copy, in builds with the
/// Eternal cards. With Stronghold Gambit, the owner of a revealed Phyrexian
/// Metamorph is asked what it copies, where the game stopped before. The land
/// for a copy of Mox Diamond is discarded only if the copy enters (#1636).
/// Exhume no longer stops the game when Containment Priest exiles the
/// caster's creature beside such a copy (#1703). A Containment Priest that
/// enters together with other cards no longer exiles them, and one that
/// leaves in the same event still does (#1718). A Phyrexian Metamorph that
/// Metamorphosis Fanatic returns never becomes the hidden card of a face-down
/// permanent. It becomes a 2/2 without a name, or the game stops if the card
/// catalog has no such form (#1635).
///
/// 95 changes two things in builds with the Eternal cards. The waiting copy
/// trigger of Chandra, Hope's Beacon now follows its spell: the copy gets the
/// last targets that Misdirection or Commandeer gave the spell, even if the
/// spell has left the stack, and the player who cast the spell keeps the copy
/// (#1331). When a response resolves above a printed draw spell such as
/// Brainstorm, what it draws no longer counts as that spell's own draws,
/// which could halt the game (#1177).
///
/// 94 lets Absorbing Man trigger in his controller's first main phase only
/// from the battlefield and only while he has his printed abilities. He no
/// longer triggers from the library, hand, graveyard or exile, or as an Elk.
/// Thousand Moons Smithy follows the same rule, and no longer triggers with
/// its back face up (#1534).
///
/// 93 makes day and night follow the turn that was really taken last, not a
/// turn skipped with Time Vault. Daybound permanents turn over before Winter
/// Orb or Winter Moon asks for a land and as they phase in, and what triggers
/// then waits for the upkeep (#1559). In builds with the Eternal cards,
/// Skateboard no longer taps a tapped permanent again (#1490).
///
/// 92 ends the effect of Tishana's Tidebinder for good when it phases out
/// (#1214), and accepts a life payment that was right when it was made even
/// if the Tidebinder that held Bloodletter of Aclazotz has gone since
/// (#1501). While Stasis skips a player's untap step, nothing of theirs
/// phases in (#1503), and whether it skips the step is settled once for all
/// of it (#1531). An activated draw counts Quantum Riddler once (#1504).
/// Iron-Shield Elf, which only builds with the Eternal cards have, no
/// longer taps itself again while tapped (#1547). In those builds Bind the
/// Monster, Floodpits Drowner and Braided Net no longer tap a tapped
/// permanent again either; other builds still record that tap (#1548).
///
/// 91 stops Mana Short, Gigadrowse and the tap effect that Rishadan Port
/// shares with five other cards from tapping a tapped permanent again
/// (#1479). That shared effect is corrected only in builds with the Eternal
/// cards; other builds still record the extra tap.
/// Dispatch, Sewer-veillance Cam, Rejoinder and Greatsword of Tyr
/// no longer tap a tapped creature again (#1492). Disruptor Flute and
/// Anointed Peacekeeper compare the chosen name with the spell being cast
/// (#1484). Omniscience and Aluren no longer offer to waive a bestow cost
/// (#1485). A Replicate copy of Consign to Memory may target its original
/// while the original is colorless (#1454). Storm copies belong to the
/// player who cast the spell (#1216).
///
/// 90 stops Debt to the Deathless, Last Breath, Return to Dust, Suspend,
/// Overencumbered and Ghost Vacuum at the event that crosses the step
/// limit, before their next operation (#1133).
///
/// 89 uses the chosen printed spell form when offering and paying for
/// hand casts with Omniscience, including Ice (#1481).
///
/// 88 previews the colors of each half of Fire // Ice for cast offers
/// and form choices. Checks for protection from monocolored use the
/// spell's current colors (#1478).
///
/// 87 uses the chosen half's colors when a resolving copy of Ice
/// rechecks its target before tapping it (#1476).
///
/// 86 uses the chosen half's colors when a copy of Fire rechecks its
/// targets and applies damage prevention as it resolves (#1473).
///
/// 85 uses the chosen half's colors while a physical Fire // Ice spell
/// resolves, including Fire's target and damage checks (#1470).
///
/// 84 lets Dispel target instant Adventures and their live copies by
/// checking the chosen spell form on the stack (#1468).
///
/// 83 uses a live Standard spell copy's chosen form to determine its
/// color for targeting and resolution (#1467).
///
/// 82 uses the current colors of original Standard spells on the stack
/// and Limited permanents for targeting and resolution (#1465).
///
/// 81 checks the effective colors of Standard permanents when choosing
/// targets and resolving spells, even without text changes (#1435).
///
/// 80 counts a returned Ajani as a new permanent when Ajani, Nacatl
/// Avenger checks for another red permanent (#1456).
///
/// 79 checks effective colors when casting with Mystic Forge or searching
/// with Ugin, Eye of the Storms (#1453). The opponent no longer sees how
/// many cards match Ugin's search (#1457).
///
/// 78 uses effective colors when Consign to Memory targets or counters a
/// spell, It That Heralds the End boosts other creatures, and Ajani,
/// Nacatl Avenger checks for another red permanent (#1437).
///
/// 77 preserves the color chosen for Painter's Servant and the type and
/// color effects of Mycosynth Lattice through later ability loss. Spending
/// mana as any color still requires an active permission (#1446).
///
/// 76 uses each library card's effective color when Merchant Scroll or
/// Eye of Ugin's search ability resolves, accounting for the entry order
/// of Mycosynth Lattice and Painter's Servant (#1436).
///
/// 75 applies Standard land animations, creature upgrades and Auras in
/// timestamp order when they set colors (#1434).
///
/// 74 lets spells and activated abilities use another source for a single
/// colored symbol when a granted tap would leave too little mana for the
/// generic cost (#1432).
///
/// 73 orders Painter's Servant, Mycosynth Lattice, color-setting Auras,
/// Surge Engine and land animations by timestamp. Spells and their copies
/// use the chosen spell form for color, including when Lattice leaves.
/// Crew no longer restores an animated land's earlier creature subtype
/// through Swift Reconfiguration (#1408, #1409).
///
/// 72 lets a player pay life for a Phyrexian symbol when a spell or
/// activated ability needs the available mana for its generic cost (#1416).
///
/// 71 lets a player casting Bitter Triumph with Bolas's Citadel pay
/// 3 life instead of discarding a card, in addition to Citadel's 2 life (#1398).
///
/// 70 lets spells and activated abilities pay generic costs from a full
/// color to make room for triggered mana when other payments fail (#1361).
///
/// 69 applies Oko's Elk effect to face-down permanents and orders its
/// type and color changes with Unable to Scream and Painter's Servant
/// by timestamp (#1120, #1124).
///
/// 68 lets a paid Arcane Denial counter a Misdirection that targets
/// it when both spells were cast from hand (#1346).
///
/// 67 checks Phyrexian Tower and Lazotep Quarry mana replacements and
/// pool capacity after paying the selected creature cost (#1333).
///
/// 66 orders Rain of Filth grants and ability removal by the latest
/// resolution affecting each land this turn (#1389).
///
/// 65 keeps Cauldron activations through land type changes and applies
/// ability removal to each Longbow at its attachment timestamp (#1386).
///
/// 64 keeps creature lands tapped under Tsabo's Web while Equipment or
/// Agatha's Soul Cauldron grants a nonmana activated ability (#1356).
///
/// 63 charges Gloom's tax before sacrificing a white enchantment land
/// to Rain of Filth and checks room for the black mana after payment (#1383).
///
/// 62 requires explicit payment for a white enchantment land's tap
/// under Gloom. Check room for its output and triggers after paying
/// and keep the taxed land out of automatic payment (#1382).
///
/// 61 applies activation restrictions to the host's current name,
/// keeps special actions separate, and charges borrowed mana abilities
/// for Gloom with the applicable artifact reductions. Peacekeeper and
/// Zirda still exempt mana abilities (#1339).
///
/// 60 keeps Rain of Filth's sacrifice separate from retained Stage and
/// Equipment abilities and requires room for the black mana (#1375).
///
/// 59 tracks Urza's Saga's two grants independently through changes of
/// copied land. A countered chapter grants no ability. A creature land
/// keeps separate Stage, Equipment and Cauldron actions (#1357).
///
/// 58 lets automatic payment retry a land's one-mana grant when its
/// printed yield and tap triggers would overfill the pool. Delve still
/// exiles the fewest cards, so that tap can save a graveyard card (#1347).
///
/// 57 lets spells spend more than 255 mana of one color across the
/// ordinary pool and eligible restricted units. Shanna's draw payment
/// keeps its per-color cap and excludes spell-only mana (#1329).
///
/// 56 shows phased-out permanents in Cube play and history and refuses
/// them in scoring and search (#946).
///
/// 55 makes Tsabo's Web check a land's current nonmana abilities at
/// untap, including the copy ability kept by Thespian's Stage and the
/// Construct ability granted by Urza's Saga. Arena of Glory's exert
/// ability produces mana and does not keep it tapped under the Web (#1338).
///
/// 54 shows pending escape routes, card types and separate payments
/// so Cube games can continue through these choices (#1335).
///
/// 53 lets a spell or ability that targeted a prepared copy resolve with an
/// illegal target after that copy has left the stack, instead of halting
/// (#1229).
///
/// 52 applies land mana replacements and triggered mana to Arena of
/// Glory's exert ability. Name restrictions that exempt mana abilities
/// allow exert and both Spirit Guides (#1324).
///
/// 51 shows the exile cost when a card without a printed escape ability
/// is cast using Underworld Breach's escape, so the game can continue
/// (#1336).
///
/// 50 lets Tolarian Academy, Serra's Sanctum and Urza's Workshop add
/// more than eight mana in chosen taps and automatic payment. It hides
/// taps whose output would overfill a color. A mana addition that still
/// exceeds pool capacity stops the game (#1325).
///
/// 48 keeps distinct tap costs under Damping Sphere and checks capacity
/// after paying the cost and applying spending restrictions (#1323).
///
/// 45 preserves distinct costs and effects under Contamination and
/// checks space for the final ordinary and restricted mana (#1317).
///
/// 43 keeps the colorless tap granted by Imprisoned in the Moon free
/// of the enchanted permanent's printed object costs (#1316).
///
/// 42 applies Contamination to the land's own mana before independent
/// triggered mana abilities resolve (#1315).
///
/// 41 keeps Petrified Hamlet's colorless tap alongside a named land's
/// different printed mana ability (#1313).
///
/// 40 keeps a separate plain land tap when the same color has a cost,
/// restriction or different yield. CubeV1 distinguishes the actions (#1309).
///
/// 39 applies It That Heralds the End at the announced X and offers only
/// payable X values when its discount leaves a gap (#1306).
///
/// 38 includes castable back faces in the creature types offered by Cavern
/// of Souls, Secluded Courtyard and Shared Triumph. Case variants share a
/// stable menu position. Restricted spell mana and stack subtype queries
/// use the face actually cast (#1305).
///
/// 37 uses the chosen spell's effective colors for reductions, taxes and
/// colorless Eldrazi mana. Overload keeps the printed spell colors when
/// quoted and on the stack, subject to Painter and Lattice (#1304).
///
/// 36 ties Cavern of Souls protection to the selected creature spell and
/// the restricted mana spent on it, including floated mana (#1302).
///
/// 35 checks Veil of Summer against spell colors at the time of the
/// cast, including split halves and spells that resolve as copies (#1300).
///
/// 34 applies Mai, Scornful Striker's life loss to the selected spell
/// form, including Adventure, Omen and bestow (#1298).
///
/// 33 counts noncreature spell forms for Council of Reeds and The
/// Fantasticar even after the spell leaves the stack (#1296).
///
/// 32 checks Meddling Mage, Abeyance and Ranger-Captain of Eos against
/// the spell form selected through Underworld Breach (#1294).
///
/// 31 checks Deafening Silence, Gaddock Teeg and Lavinia against the
/// selected spell form and counts noncreature spells as cast (#1292).
///
/// 30 counts lands entering under Searing Blaze's controller this turn,
/// including entries from effects and landfall through cleanup priority
/// (#1290).
///
/// 29 checks for illegal attachments when Tough Cookie's animation ends,
/// even if no hand-size discard was required (#1288).
///
/// 28 expires regeneration shields, Incinerate's restriction, Devoted
/// Caretaker's protection, Circle of Protection shields, Wild Mongrel's
/// color and land types from Vision Charm and Navigator's Compass before
/// cleanup priority. It also checks Utopia Sprawl when its land stops
/// being a Forest (#1286).
///
/// 27 ends the effects of Yawgmoth's Will, Gaea's Will, Suplex, Ethereal
/// Haze, Emry, Shadowspear and Rain of Filth before cleanup priority and
/// checks for illegal attachments when The Fantasticar stops being a
/// creature (#1284).
///
/// 26 ends Abeyance, Apostle's Blessing and the graveyard cast permission
/// from Jace, Telepath Unbound before cleanup priority (#1280).
///
/// 25 ends temporary color protection, Nomads en-Kor's redirection and the
/// tap trigger from Legolas's Quick Reflexes before cleanup priority (#1278).
///
/// 24 ends Snapcaster Mage's flashback grant and the casting restrictions
/// from Orim's Chant and Xantid Swarm before cleanup priority (#1276).
///
/// 23 checks for illegal attachments in cleanup when a Shifting Woodland
/// or Saheeli copy expires without a hand-size discard (#1274).
///
/// 22 checks for deaths in cleanup when Restless Vinestalk's temporary
/// base power and toughness expire after the land leaves (#1272).
///
/// 21 checks for deaths and triggers when toughness bonuses or power/toughness
/// switches expire without a hand-size discard in Standard and later catalogs
/// (#1270).
///
/// 20 ends the effects of Veil of Summer and the protection granted by
/// Seasoned Dungeoneer before players get priority in cleanup (#1268).
///
/// 19 checks for state-based actions and triggers when Crew ends in
/// cleanup without a hand-size discard (#1259).
///
/// 18 checks for state-based actions and triggers when a permanent's
/// own animation ends in cleanup without a hand-size discard (#1246).
///
/// 17 ends Liquimetal Coating and Life after the hand-size discard and
/// before players get priority in each cleanup step (#1219).
///
/// 16 stops an over-limit card move or discard before the effect chooses
/// a random card or shuffles a library (#1133).
///
/// 15 keeps a creature's direct entry triggers when Flash sacrifices it.
/// Players choose targets after Flash finishes resolving (#1207).
///
/// 14 stops six Pauper effects when a tap, zone change, mana addition,
/// discard or sacrifice exceeds the step limit (#1133).
///
/// 13 stops destruction and lethal damage at a regeneration tap overrun
/// and both Spirit Guide mana abilities at an exile overrun (#1133).
///
/// 12 stops Eternal resolution at the first overrun before scheduling a
/// return, granting an ability, or searching the remaining library (#1133).
///
/// 11 stops card effects, linked entry and legacy damage replay on the first
/// step overrun, before later choices, shuffles or history reads (#1133).
///
/// 10 keeps a cast Metamorph's face-down donor anonymous and distinguishes
/// physical cards from created tokens through copy effects (#945).
///
/// 9 resumes spell copies after discard, preserves the departing form and
/// controller for copied damage sources and Parallax Wave, and checks
/// granted waterbend payments against available mana sources (#945).
///
/// 8 places the reflexive Guide of Souls trigger before priority after
/// the energy payment, even when that payment emits no event (#1131).
///
/// 7 counts each unit spent from a multi-mana tap and makes room for
/// triggered mana when choosing an ordinary or restricted payment (#1189).
///
/// 6 distinguishes Tablet of Discovery's two mana abilities and accounts
/// for both red units and their spending restriction (#1186).
///
/// 5 binds departures, Aura returns and recasts to the correct incarnation
/// (#1110, #1195, #1107 and #1108).
///
/// 4 preserves redirected Storm targets and the immediate parent and owner
/// of nested Chain copies (#1172 and #1125).
///
/// 3 keeps temporary effects active through the hand-size discard and
/// captures discard triggers before cleanup removes those effects (#1118).
///
/// 2 permits printed convoke and improvise with library mana permissions (#1049).
///
/// 1: the first recorded version. It includes "Complete dungeons after their
/// room abilities leave the stack" (`5a8491a24`, merged by #566); engines that
/// predate that change record no rules version.
pub const ENGINE_RULES_VERSION_V1: u32 = 105;

pub const ENGINE_IDENTITY_SCHEMA_V1: &str = "mtg-kernel-engine-identity/v1";

/// This build's engine identity.
pub fn engine_identity_v1() -> Value {
    json!({
        "schema": ENGINE_IDENTITY_SCHEMA_V1,
        "git_commit": env!("MTG_KERNEL_BUILD_GIT_HEAD"),
        "tracked_tree_sha256": env!("MTG_KERNEL_BUILD_TRACKED_TREE_SHA256"),
        "git_clean": env!("MTG_KERNEL_BUILD_GIT_CLEAN") == "true",
        "rules_version": ENGINE_RULES_VERSION_V1,
    })
}

/// One plain phrase for an identity, recorded or running. Missing fields
/// read as `unknown`, so a malformed record still prints.
pub fn describe_engine_identity_v1(identity: &Value) -> String {
    let text = |key: &str| {
        identity[key]
            .as_str()
            .map_or_else(|| "unknown".to_owned(), str::to_owned)
    };
    let clean = match identity["git_clean"].as_bool() {
        Some(true) => "clean",
        Some(false) => "dirty",
        None => "clean status unknown",
    };
    let rules = identity["rules_version"]
        .as_u64()
        .map_or_else(|| "unknown".to_owned(), |version| version.to_string());
    format!(
        "commit {}, tracked tree {}, {clean}, rules version {rules}",
        text("git_commit"),
        text("tracked_tree_sha256"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_names_this_build_and_the_rules_version() {
        let identity = engine_identity_v1();
        assert_eq!(identity["schema"], ENGINE_IDENTITY_SCHEMA_V1);
        assert_eq!(identity["git_commit"], env!("MTG_KERNEL_BUILD_GIT_HEAD"));
        assert_eq!(
            identity["tracked_tree_sha256"],
            env!("MTG_KERNEL_BUILD_TRACKED_TREE_SHA256")
        );
        assert_eq!(
            identity["git_clean"],
            env!("MTG_KERNEL_BUILD_GIT_CLEAN") == "true"
        );
        assert_eq!(identity["rules_version"], ENGINE_RULES_VERSION_V1);
        assert_eq!(identity, engine_identity_v1(), "deterministic");
        let described = describe_engine_identity_v1(&identity);
        assert!(described.contains(env!("MTG_KERNEL_BUILD_GIT_HEAD")));
        assert!(described.contains(&format!("rules version {ENGINE_RULES_VERSION_V1}")));
        assert_eq!(
            describe_engine_identity_v1(&Value::Null),
            "commit unknown, tracked tree unknown, clean status unknown, rules version unknown"
        );
    }
}
