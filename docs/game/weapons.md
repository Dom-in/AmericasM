# Weapons (build b99f876b)

These are the game's weapon specs on this build. They were read from the weapon metadata (`packs/base/data/weapons/weapon_metadata`, PSO). One weapon can have several specs, such as a default and a short-barrel version.

- **Weapon hash:** joaat of the weapon name.
- **Spec hash:** the hash the game uses for the item. It is what `crates/americasm-proto/src/game_weapons.rs` calls an item hash: 124 of the item hashes there are spec hashes in this table. For example, `DEFAULT_PISTOL_ITEM` (`0x29EB8AE0`) is `weaponspec_pistol_fiftycal_default`, the Fairview Kalinga .50. Specs whose names aren't known show only the hash.
- **Group:** joaat of `group_<name>`. The game's weapon group, as in `WeaponGroup`. `(none)` is for vehicle weapons and damage causes.
- **Damage:** the spec's base damage.

GTA V weapon hashes like `WEAPON_PISTOL` (`0x1B06D571`) don't exist on this build. `game_item_for` maps them to a real item.

The specs with no display name and no group are damage causes, not weapons. They are what the [last-damage record](engine-facts.md#last-damage-record-ecs-component-26) holds as the cause of death. For example, `weapon_fall` has spec hash `0x4C9EF866`.

| Weapon | Weapon hash | Spec hash | Spec | Display name | Group | Damage |
| --- | --- | --- | --- | --- | --- | --- |
| `vehicle_weapon_gun_turret` | `0x22498E3C` | `0x5AAE9333` |  | Machine Gun | (none) | 40 |
| `vehicle_weapon_missile_turret` | `0x45EAE10D` | `0x153CA05F` |  | Rocket Turret Apc | (none) | 50 |
| `vehicle_weapon_missile_turret` | `0x45EAE10D` | `0x4E585B87` |  | Missiles | (none) | 50 |
| `vehicle_weapon_missile_turret` | `0x45EAE10D` | `0x750A50D2` |  | Missile Turret Jet | (none) | 50 |
| `vehicle_weapon_player_buzzard` | `0x46B89C8E` | `0x6AF53031` |  |  | (none) | 80 |
| `vehicle_weapon_rocket_turret` | `0x3F273463` | `0xB6579B91` |  | Missile | (none) | 100 |
| `vehicle_weapon_rocket_turret` | `0x3F273463` | `0xCEA17E4B` |  | Rockets | (none) | 100 |
| `vehicle_weapon_searchlight` | `0xCDAC517D` | `0x9F8BDBF9` |  | Searchlight | (none) |  |
| `vehicle_weapon_spray` | `0x4E5063D4` | `0x0555971D` |  | Spray Chemicals | (none) | 0 |
| `vehicle_weapon_spray` | `0x4E5063D4` | `0x12913194` |  |  | (none) | 0 |
| `vehicle_weapon_spray` | `0x4E5063D4` | `0x2E1BE8A9` |  |  | (none) | 0 |
| `vehicle_weapon_spray` | `0x4E5063D4` | `0x38CAF4D1` |  |  | (none) | 0 |
| `vehicle_weapon_spray` | `0x4E5063D4` | `0x59AF43D5` |  | Spray | (none) | 0 |
| `vehicle_weapon_spray` | `0x4E5063D4` | `0x7635EFA6` |  | Spray | (none) | 0 |
| `vehicle_weapon_spray` | `0x4E5063D4` | `0x85E41350` |  | Manure Spray | (none) | 0 |
| `vehicle_weapon_spray` | `0x4E5063D4` | `0xE8C3DDF6` |  |  | (none) | 0 |
| `vehicle_weapon_tank` | `0x73F7C04B` | `0x163B0DF6` |  | Tank Cannon | (none) | 50 |
| `vehicle_weapon_tank` | `0x73F7C04B` | `0x33B3A657` |  | Tank Cannon | (none) | 50 |
| `vehicle_weapon_water_cannon` | `0x67D18297` | `0x8CC22E4A` |  | Water Cannon | (none) | 0 |
| `weapon_bleeding` | `0x8B7333FB` | `0xA7C6FE59` |  |  | (none) | 0 |
| `weapon_drowning` | `0xFF58C4FB` | `0xA4360175` |  |  | (none) | 0 |
| `weapon_drowning_in_vehicle` | `0x736F5990` | `0xF9F74865` |  |  | (none) | 0 |
| `weapon_electric_fence` | `0x92BD4EBB` | `0x25AE43EE` |  |  | (none) | 5 |
| `weapon_explosion` | `0x2024F4E8` | `0x27F25C0E` |  |  | (none) | 0 |
| `weapon_fall` | `0xCDC174B0` | `0x4C9EF866` |  |  | (none) | 0 |
| `weapon_fire` | `0xDF8E89EB` | `0x402A95E0` |  |  | (none) | 0 |
| `weapon_machinery` | `0x8C2CF5C7` | `0x2A840BC3` |  |  | (none) | 0 |
| `weapon_poison` | `0x154DEAAE` | `0xACED139B` |  |  | (none) | 0 |
| `weapon_rammed_by_car` | `0x07FC7D7A` | `0xCEF2385B` |  |  | (none) | 0 |
| `weapon_rotors` | `0xC53C030C` | `0x2F98FEF7` |  |  | (none) | 0 |
| `weapon_run_over_by_car` | `0xA36D413E` | `0x2335D2E1` |  |  | (none) | 0 |
| `weapon_script` | `0x90F14D37` | `0xBC06B800` |  |  | (none) | 0 |
| `weapon_smoke` | `0xBD194338` | `0x5909133F` |  |  | (none) | 0 |
| `weapon_cactus` | `0xDFF11FAF` | `0x0D058A12` |  |  | `0x24ee960d` | 0 |
| `weapon_special_stungun` | `0x4B741DB7` | `0xF591E1D5` |  | Coil Shocker | `0x29268262` | 1 |
| `weapon_sports_fishingrod` | `0xF71EAF88` | `0xCCCA787D` |  | Fishing Rod | `0xc715f939` |  |
| `weapon_tool_binoculars` | `0x39E0C0CD` | `0x9B1C613C` |  | Binoculars | `0xc715f939` |  |
| `weapon_tool_binoculars` | `0x39E0C0CD` | `0xA120AF7B` |  |  | `0xc715f939` |  |
| `weapon_tool_camera` | `0xD0F2F2E7` | `0xA6023444` |  | Camera | `0xc715f939` |  |
| `weapon_tool_detector` | `0x0A79C7CC` | `0xD17E2826` | `weaponspec_tool_detector_default` | Metal Detector | `0xc715f939` |  |
| `weapon_tool_flashlight` | `0xE7085172` | `0xEBA4BBDE` |  | Flashlight | `0xc715f939` |  |
| `weapon_tool_fuelcan` | `0x018F98F8` | `0xA2FB1CAE` |  | Gas Can | `0xc715f939` | 0 |
| `weapon_heavy_combatmg` | `0x65DCF7A5` | `0xD1882243` | `weaponspec_heavy_combatmg_default` | AdB M350 | group_heavy | 55 |
| `weapon_heavy_gpmg` | `0x13B12163` | `0xF2FB85F4` | `weaponspec_heavy_gpmg_default` | Goodwin LMG 6 | group_heavy | 65 |
| `weapon_launched_compactgl` | `0x75086B75` | `0x9A605B86` | `weaponspec_launched_compactgl_default` | Hillinger Boomer | group_launcher | 50 |
| `weapon_launched_grenade` | `0xCCE1EA26` | `0x7115D13A` | `weaponspec_launched_grenade_default` | Deever Tech GLR40 | group_launcher | 50 |
| `weapon_launched_rpg` | `0x81F9D8A3` | `0x1FEF3CBD` | `weaponspec_launched_rpg_default` | Hauners H-AT | group_launcher | 90 |
| `weapon_launched_rpg` | `0x81F9D8A3` | `0x5DDF8E20` | `weaponspec_launched_rpg_homing` |  | group_launcher | 90 |
| `weapon_launched_speargun` | `0xC2053771` | `0x9C7767FE` |  | Arras Bullhead | group_launcher | 50 |
| `weapon_melee_bat` | `0x9F870712` | `0x44B3E022` |  | Spade | group_melee | 70 |
| `weapon_melee_bat` | `0x9F870712` | `0x57DF654F` |  |  | group_melee | 70 |
| `weapon_melee_bat` | `0x9F870712` | `0x29E48687` | `weaponspec_melee_bat_default` | Baseball Bat | group_melee | 70 |
| `weapon_melee_bat` | `0x9F870712` | `0xA856495A` | `weaponspec_melee_bat_metal` | Aluminum Bat | group_melee | 70 |
| `weapon_melee_bat` | `0x9F870712` | `0x2EDAFB4B` | `weaponspec_melee_pipe_01a` | Pipe | group_melee | 70 |
| `weapon_melee_bat` | `0x9F870712` | `0xDC972F17` | `weaponspec_melee_wrench_01a` | Pipe Wrench | group_melee | 70 |
| `weapon_melee_baton` | `0x42E64E68` | `0x304358ED` |  | Baton | group_melee | 70 |
| `weapon_melee_crowbar` | `0x0365E128` | `0xD39BACD9` |  | Crowbar | group_melee | 70 |
| `weapon_melee_hammer` | `0xEE655336` | `0x3BB4EDF6` |  | Claw Hammer | group_melee | 70 |
| `weapon_melee_hammer` | `0xEE655336` | `0xF59F9D17` | `weaponspec_melee_hammer_01a` | Claw Hammer | group_melee | 70 |
| `weapon_melee_hammer` | `0xEE655336` | `0x573FE73A` | `weaponspec_melee_hammer_03a` | Claw Hammer | group_melee | 70 |
| `weapon_melee_hammer` | `0xEE655336` | `0x72E7B75C` | `weaponspec_melee_mallethammer_01a` | Mallet | group_melee | 70 |
| `weapon_melee_hammer` | `0xEE655336` | `0x6531E559` | `weaponspec_melee_spanner_04a` | Wrench | group_melee | 70 |
| `weapon_melee_hammer` | `0xEE655336` | `0x535741A4` | `weaponspec_melee_spanner_04b` | Wrench | group_melee | 70 |
| `weapon_melee_hammer` | `0xEE655336` | `0x92B24A47` | `weaponspec_melee_toolhammer_02a` | Club Hammer | group_melee | 70 |
| `weapon_melee_hammer` | `0xEE655336` | `0xC64CC482` | `weaponspec_melee_torquewrench_01a` | Torque Wrench | group_melee | 70 |
| `weapon_melee_hammer` | `0xEE655336` | `0x2ADA4BA0` | `weaponspec_melee_wrench_01b` | Pipe Wrench | group_melee | 70 |
| `weapon_melee_knife` | `0xDB21AC8C` | `0x1F1A340C` |  | Fillet Knife | group_melee | 150 |
| `weapon_melee_knife` | `0xDB21AC8C` | `0x8A545EC9` |  | Vegetable Knife | group_melee | 150 |
| `weapon_melee_knife` | `0xDB21AC8C` | `0x98E79C22` |  | Chef's Knife | group_melee | 150 |
| `weapon_melee_knife` | `0xDB21AC8C` | `0x4969611C` | `weaponspec_melee_knife_combat` | Combat Knife | group_melee | 150 |
| `weapon_melee_knife` | `0xDB21AC8C` | `0x6B992EEE` | `weaponspec_melee_knife_default` | Hunting Knife | group_melee | 150 |
| `weapon_melee_knife` | `0xDB21AC8C` | `0xEC26DA4A` | `weaponspec_melee_knife_diver` | Diving Knife | group_melee | 150 |
| `weapon_melee_knife` | `0xDB21AC8C` | `0x8D6185FC` | `weaponspec_melee_knife_fixed` | Bushcraft Knife | group_melee | 150 |
| `weapon_melee_knife` | `0xDB21AC8C` | `0xA17B7528` | `weaponspec_melee_knife_survival` | Survival Knife | group_melee | 150 |
| `weapon_melee_knife_folding` | `0xDCB2C88F` | `0xBB98E9A9` | `weaponspec_melee_knife_edc` | EDC Knife | group_melee | 121 |
| `weapon_melee_knife_spring` | `0x69F8257C` | `0x3DEF9F33` | `weaponspec_melee_knife_switchblade` | Switchblade | group_melee | 121 |
| `weapon_melee_knuckle` | `0xA219CC0B` | `0xE9578D10` | `weaponspec_melee_knuckle_default` | Brass Knuckles | group_melee | 15 |
| `weapon_melee_machete` | `0x28950C71` | `0xD5B28DE0` | `weaponspec_melee_cleaver_01a` | Cleaver | group_melee | 150 |
| `weapon_melee_machete` | `0x28950C71` | `0xED6E6008` | `weaponspec_melee_machete_default` | Machete | group_melee | 150 |
| `weapon_melee_poolcue` | `0x252AA32C` | `0x25DCBACC` | `weaponspec_melee_poolcue_default` | Pool Cue | group_melee | 0 |
| `weapon_melee_sledgehammer` | `0xE5A93A13` | `0x027DF103` |  | Sledgehammer | group_melee | 90 |
| `weapon_melee_sledgehammer` | `0xE5A93A13` | `0xCD41EFD4` |  |  | group_melee | 90 |
| `weapon_melee_sledgehammer` | `0xE5A93A13` | `0xFB1F3128` |  | Shovel | group_melee | 90 |
| `weapon_sports_golfclub` | `0x0B7318B4` | `0x0208AC5F` | `weaponspec_sports_golf_driver_default` | Golf Club | group_melee | 0 |
| `weapon_sports_golfclub` | `0x0B7318B4` | `0x2B14D923` | `weaponspec_sports_golf_iron_default` | Golf Club | group_melee | 0 |
| `weapon_sports_golfclub` | `0x0B7318B4` | `0x1D1EABBB` | `weaponspec_sports_golf_putter_default` | Golf Club | group_melee | 0 |
| `weapon_sports_golfclub` | `0x0B7318B4` | `0x74FBF8D2` | `weaponspec_sports_golf_putter_mini` | Golf Club | group_melee | 0 |
| `weapon_sports_golfclub` | `0x0B7318B4` | `0x6D3C24F6` | `weaponspec_sports_golf_wedge_default` | Golf Club | group_melee | 0 |
| `weapon_sports_tennis_racket` | `0x359273AB` | `0x7B806ACE` |  | Tennis Racket | group_melee | 0 |
| `weapon_pistol_civilian` | `0x809294A5` | `0xA0F6D6A7` | `weaponspec_pistol_civilian_default` | Scorpio Nipper .38 | group_pistol | 20 |
| `weapon_pistol_fiftycal` | `0xDF1F5308` | `0x7F0243FE` |  | Pistol | group_pistol | 60 |
| `weapon_pistol_fiftycal` | `0xDF1F5308` | `0x29EB8AE0` | `weaponspec_pistol_fiftycal_default` | Fairview Kalinga .50 | group_pistol | 60 |
| `weapon_pistol_military` | `0xD5DC4865` | `0xB46F4EFE` | `weaponspec_pistol_military_burst` | Girardi ES18 | group_pistol | 23 |
| `weapon_pistol_military` | `0xD5DC4865` | `0x362C337E` | `weaponspec_pistol_military_default` | Girardi ES9 | group_pistol | 23 |
| `weapon_pistol_polymer` | `0x63573CFA` | `0x58A6DAA2` | `weaponspec_pistol_polymer_auto` | Klose K17 MCD | group_pistol | 25 |
| `weapon_pistol_polymer` | `0x63573CFA` | `0x5875B5DC` | `weaponspec_pistol_polymer_default` | Klose K17 | group_pistol | 25 |
| `weapon_pistol_service` | `0x62FDA717` | `0x63701876` | `weaponspec_pistol_service_default` | Duke 1922 | group_pistol | 40 |
| `weapon_pistol_tactical` | `0x20BEE50F` | `0x9FCAD864` | `weaponspec_pistol_tactical_default` | Schlamm DRX | group_pistol | 30 |
| `weapon_special_flaregun` | `0xBD241CA3` | `0xCECD88AB` |  | Arras Flasher | group_pistol | 1 |
| `weapon_revolver_civilian` | `0xF1C1575A` | `0xB0942FB7` | `weaponspec_revolver_civilian_default` | Hawk & Little .38 | group_revolver | 35 |
| `weapon_revolver_compact` | `0x904E93C4` | `0x40C2BFB8` | `weaponspec_revolver_compact_default` | Wortham WCR1 | group_revolver | 25 |
| `weapon_revolver_heavy` | `0xDF7BBA8C` | `0xA96D4140` | `weaponspec_revolver_heavy_default` | Scorpio Akulus | group_revolver | 55 |
| `weapon_revolver_long` | `0xA5DBC466` | `0x796A1F2A` | `weaponspec_revolver_long_default` | Hawk & Little Morgan | group_revolver | 50 |
| `weapon_revolver_magnum` | `0x02D20B5C` | `0x63900E61` | `weaponspec_revolver_magnum_default` | Duke Mustang .357 | group_revolver | 45 |
| `weapon_autorifle_assault` | `0x77CB0C4D` | `0x5DD5E66D` | `weaponspec_autorifle_assault_default` | Kozlov KZ-59 | group_rifle | 20 |
| `weapon_autorifle_assault` | `0x77CB0C4D` | `0x01B42DD9` | `weaponspec_autorifle_assault_short` | Kozlov Hind | group_rifle | 20 |
| `weapon_autorifle_battle` | `0x2DC278D6` | `0xD20C3144` | `weaponspec_autorifle_battle_default` | AdB FRA | group_rifle | 26 |
| `weapon_autorifle_bullpup` | `0x9FDF45FC` | `0x1CDD313E` | `weaponspec_autorifle_bullpup_default` | Hillinger Heathen | group_rifle | 30 |
| `weapon_autorifle_carbine` | `0x90B5D44C` | `0x298D4E30` | `weaponspec_autorifle_carbine_default` | Duke 556 | group_rifle | 22 |
| `weapon_autorifle_special` | `0x99099ECD` | `0xA13BCF8E` |  | Assault Rifle | group_rifle | 22 |
| `weapon_autorifle_special` | `0x99099ECD` | `0xB371B958` | `weaponspec_autorifle_special_default` | Vom Feuer VF-G1 | group_rifle | 22 |
| `weapon_tacrifle_carbine` | `0xABAAB924` | `0xE685E32F` | `weaponspec_tacrifle_carbine_default` | Hawk & Little Mediator | group_rifle | 27 |
| `weapon_tacrifle_hunting` | `0xDA6EA1DD` | `0x77080F3E` | `weaponspec_tacrifle_hunting_default` | Wortham W-14 | group_rifle | 30 |
| `weapon_tacrifle_marksman` | `0x26CE0483` | `0xCF339C0D` | `weaponspec_tacrifle_marksman_adv` | Hillinger M306 TMR | group_rifle | 35 |
| `weapon_tacrifle_marksman` | `0x26CE0483` | `0xACBF3E81` | `weaponspec_tacrifle_marksman_default` | Hillinger M306 | group_rifle | 35 |
| `weapon_tacrifle_sporting` | `0x1EF1556B` | `0x5694B416` | `weaponspec_tacrifle_sporting_default` | Wortham W-22 | group_rifle | 14 |
| `weapon_shotgun_assault` | `0x69CBA836` | `0xE33BF980` |  | Shotgun | group_shotgun | 27 |
| `weapon_shotgun_assault` | `0x69CBA836` | `0x8A47693C` | `weaponspec_shotgun_assault_default` | Goodwin Comshot 12 | group_shotgun | 27 |
| `weapon_shotgun_auto` | `0xC619B3F6` | `0x62315124` | `weaponspec_shotgun_auto_default` | Kozlov KVGA-12 | group_shotgun | 21 |
| `weapon_shotgun_combat` | `0x78FC1023` | `0xA4C51AAE` | `weaponspec_shotgun_combat_default` | Girardi Super400 | group_shotgun | 21 |
| `weapon_shotgun_double` | `0x77710C3E` | `0x6EE185AC` | `weaponspec_shotgun_double_default` | Mason & Keen Longshot | group_shotgun | 30 |
| `weapon_shotgun_double` | `0x77710C3E` | `0xDD26FA33` | `weaponspec_shotgun_double_short` | Mason & Keen Shortstraw | group_shotgun | 30 |
| `weapon_shotgun_pumpaction` | `0x24690BAA` | `0xF238661C` | `weaponspec_shotgun_pumpaction_default` | Fortune & Son Moreland 850 | group_shotgun | 18 |
| `weapon_shotgun_pumpaction` | `0x24690BAA` | `0x73C0E6BD` | `weaponspec_shotgun_pumpaction_short` | Fortune & Son Gorse 425 | group_shotgun | 18 |
| `weapon_shotgun_sbs` | `0x3D2B5E55` | `0x3A7F4DE1` | `weaponspec_shotgun_sbs_default` | Shrewsbury Drifter | group_shotgun | 30 |
| `weapon_shotgun_sbs` | `0x3D2B5E55` | `0xF6A49C8C` | `weaponspec_shotgun_sbs_short` | Shrewsbury Hobo | group_shotgun | 30 |
| `weapon_shotgun_semiauto` | `0x6D9BB970` | `0x2E40179C` | `weaponspec_shotgun_semiauto_default` | Girardi AZ1200 | group_shotgun | 21 |
| `weapon_shotgun_semiauto` | `0x6D9BB970` | `0x218CBD7D` | `weaponspec_shotgun_semiauto_short` | Girardi Verro | group_shotgun | 21 |
| `weapon_smg_assault` | `0x3841E9AE` | `0x78F78BAD` | `weaponspec_smg_assault_default` | AdB PD-90 | group_smg | 26 |
| `weapon_smg_combatpdw` | `0xE0C9BF6C` | `0x42A2194A` | `weaponspec_smg_combatpdw_default` | Schlamm DW-9 | group_smg | 22 |
| `weapon_smg_compact` | `0x2600A487` | `0x9B877501` | `weaponspec_smg_compact_default` | Vom Feuer VF5 | group_smg | 22 |
| `weapon_smg_compact` | `0x2600A487` | `0xEDDA1BF8` | `weaponspec_smg_compact_short` | Vom Feuer VF5C | group_smg | 22 |
| `weapon_smg_heavy` | `0xE0F3BAF0` | `0x5EA6E528` | `weaponspec_smg_heavy_default` | BZI Vatra | group_smg | 18 |
| `weapon_smg_machine` | `0x1808B7E2` | `0x817F229B` | `weaponspec_smg_machine_default` | Zhang Wu Type 9 | group_smg | 18 |
| `weapon_smg_micro` | `0x19849D5C` | `0x241C85A2` | `weaponspec_smg_micro_default` | Wortham W-10 | group_smg | 16 |
| `weapon_smg_tactical` | `0x25C3E55B` | `0x3B209582` | `weaponspec_smg_tactical_default` | Deever Tech DSG | group_smg | 16 |
| `weapon_sniper_country` | `0x785B75A9` | `0x13A8DC79` | `weaponspec_sniper_country_default` | Fortune & Son Laird 350 | group_sniper | 70 |
| `weapon_sniper_heavy` | `0xA1AF081F` | `0xF6F083A9` | `weaponspec_sniper_heavy_default` | Fairview FF-50 | group_sniper | 120 |
| `weapon_sniper_hunter` | `0xFE6C6C73` | `0xC4E9D4ED` | `weaponspec_sniper_hunter_adv` | Shrewsbury SMS-01 | group_sniper | 70 |
| `weapon_sniper_hunter` | `0xFE6C6C73` | `0x3DB03763` | `weaponspec_sniper_hunter_default` | Shrewsbury SM-69 | group_sniper | 70 |
| `weapon_sniper_service` | `0x681AF4EE` | `0x2F824957` | `weaponspec_sniper_service_default` | Fairview FF-SR | group_sniper | 120 |
| `weapon_sports_american_football` | `0x056AB8BD` | `0x300AEA9F` |  | Football | group_sports | 5 |
| `weapon_sports_american_football` | `0x056AB8BD` | `0x9BFBEA47` |  | Mini Football | group_sports | 5 |
| `weapon_sports_american_football` | `0x056AB8BD` | `0xB77A8708` |  | Easter Egg | group_sports | 5 |
| `weapon_sports_basketball` | `0x2CB4FDBE` | `0x665A20B5` |  | Basketball | group_sports | 5 |
| `weapon_sports_flying_disc` | `0x19B78236` | `0x48281305` |  | Wheee Disc | group_sports | 5 |
| `weapon_sports_volleyball` | `0xD5AC2328` | `0xC35C9BF1` |  | Volleyball | group_sports | 5 |
| `weapon_proximity_mine` | `0x8B204E99` | `0xB6BBBE49` |  |  | group_thrown | 0 |
| `weapon_thrown_bomb` | `0xCF9294B8` | `0x25EAE03C` | `weaponspec_thrown_bomb_default` | Sticky Bomb | group_thrown | 3.5 |
| `weapon_thrown_flashbang` | `0x19CCE48B` | `0x82ACE2D4` | `weaponspec_thrown_flashbang_default` | Flash Grenade | group_thrown | 3.5 |
| `weapon_thrown_grenade` | `0xE973717C` | `0xC24E18BF` | `weaponspec_thrown_grenade_default` | Frag Grenade | group_thrown | 3.5 |
| `weapon_thrown_item` | `0xA7AC1261` | `0x0015E293` |  |  | group_thrown | 5 |
| `weapon_thrown_item` | `0xA7AC1261` | `0x7834603F` |  |  | group_thrown | 5 |
| `weapon_thrown_molotov` | `0x7067E7A7` | `0x517AB3F0` | `weaponspec_thrown_molotov_default` | Molotov | group_thrown | 3.5 |
| `weapon_alligator` | `0xB5C5D8F1` | `0x7CE5574E` | `weaponspec_alligator_default` |  | group_unarmed | 0 |
| `weapon_animal` | `0xF9FBAEBE` | `0x49D27B05` | `weaponspec_animal_default` |  | group_unarmed | 0 |
| `weapon_bear` | `0x1EC181D9` | `0xE7A06CE9` | `weaponspec_bear_default` |  | group_unarmed | 0 |
| `weapon_cougar` | `0x08D4BE52` | `0xED1CDFF9` | `weaponspec_cougar_default` |  | group_unarmed | 0 |
| `weapon_coyote` | `0x453467D1` | `0xF0C8AEDA` | `weaponspec_coyote_default` |  | group_unarmed | 0 |
| `weapon_deer` | `0xF4C67A9E` | `0x117C38E9` | `weaponspec_deer_default` |  | group_unarmed | 0 |
| `weapon_fox` | `0x33B2D208` | `0xCA18897A` | `weaponspec_fox_default` |  | group_unarmed | 0 |
| `weapon_horse` | `0x8BD282A4` | `0x05671924` | `weaponspec_horse_default` |  | group_unarmed | 0 |
| `weapon_muskrat` | `0x2D880572` | `0xE55C5763` | `weaponspec_muskrat_default` |  | group_unarmed | 0 |
| `weapon_shark` | `0x217AB34C` | `0xD09C7B82` | `weaponspec_shark_default` |  | group_unarmed | 0 |
| `weapon_snake` | `0xD8EFBC17` | `0xAA9A07A0` | `weaponspec_snake_default` |  | group_unarmed | 0 |
| `weapon_snappingturtle` | `0xEF180307` | `0x51F46B13` | `weaponspec_snapping_turtle_default` |  | group_unarmed | 0 |
| `weapon_unarmed` | `0xA2719263` | `0x5595784F` |  | Unarmed | group_unarmed | 0 |
| `weapon_wolf` | `0x0238A339` | `0x36570765` | `weaponspec_wolf_default` |  | group_unarmed | 0 |
