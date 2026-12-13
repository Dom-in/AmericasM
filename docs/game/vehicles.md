# Vehicles (build b99f876b)

These are the 328 vehicle models named on this build, with their model keys and English display names.

- **Model key:** the low 64 bits of MurmurHash3_x64_128 (seed 0) of the lower-case model name, as the game keeps it at `+0x60` of the model info. See [engine facts](engine-facts.md#model-infos-and-model-keys).
- **Display name:** the text-table label for the model. A vehicle's label is its model name, and a label's hash is joaat of the lower-case label, so `sultan` (label hash `0x39da2754`) shows as "Sultan". The names come from the game's American English text table (`data/lang/american_final`).
- **(no label):** the model has no label of its own. These are mostly trailers, train cars and similar models.

The model names come from the Kerosene model lists (MIT), which AmericasM already uses for peds. Each was matched on all 64 bits against the keys of the vehicle models (type 5) in a live model pool. The live pool has more vehicle models than this, so some are still unnamed. AmericasM's spawnable list with seats and classes is in `resources/americasm-vehicles/shared/vehicles.lua`.

GTA V names that aren't in this table, such as `adder`, don't exist on this build.

| Model | Model key | Display name |
| --- | --- | --- |
| `216cstreamer` | `0xA10BB1F7EDA7D841` | (no label) |
| `airbus` | `0xEEBAE6AD3830E800` | Airport Bus |
| `airgator` | `0x10880FEC5B245C35` | Airgator |
| `airmule` | `0x36D5B35F2DB4DECF` | Airmule |
| `airtug` | `0xF5CCDB992CA0BFD0` | Airtug |
| `akane` | `0x81C17FD1616D25F4` | Akane |
| `aleutian` | `0x96CED66C211414ED` | Aleutian |
| `allander` | `0xF6A2671DB763F034` | Allander |
| `alvinov1` | `0x303FCE14BF767611` | Alvino V1 |
| `ambulance` | `0x3B0670BEA7102573` | Ambulance |
| `ambulance2` | `0x4987C27AFC041E6D` | Ambulance |
| `animus` | `0xDA58F0E6EFC40711` | Animus |
| `apc` | `0x3E44C05A19E2EBBD` | APC |
| `aphid` | `0x64C00B97DCD65192` | Aphid |
| `arcturus` | `0x6CA96923A869BA29` | '93 Arcturus |
| `asterope2` | `0x3E06C57806FDECD2` | Asterope GZ |
| `astron` | `0x233129AD7F008CCF` | Astron |
| `avarus` | `0x94A0AD092C470C9D` | Avarus |
| `azure` | `0x56A1339AB42CC155` | Azure |
| `baletrailer` | `0x36A5593334CF0B3A` | Bale Trailer |
| `baller2` | `0xAC66DA55BED1EB5F` | Baller |
| `baller8` | `0x40992EE4E6B8203D` | Baller ST-D |
| `bandito` | `0xAE4C6DB4025AB2FE` | '77 Bandito |
| `banshee` | `0x4892BE1F9E76DE37` | Banshee |
| `benson` | `0xB1AABBE379E6C06B` | '97 Benson |
| `bfinjection4` | `0xE1548070616D0EAA` | '73 Injection |
| `biff` | `0xDDEF8843112B2F92` | Biff |
| `bison` | `0x81BDC927EE9C8D03` | Bison |
| `bison1800` | `0x090032E09079F6FE` | Bison 1800 |
| `bison3800` | `0x8F3AF4A6D6096AE5` | Bison 3800 |
| `bison4` | `0x6034E585C058FD02` | '95 Bison |
| `bison900` | `0x9F29DF31FB88898F` | '95 Bison 900 |
| `blade500` | `0x0AF5430C4343839E` | 500 |
| `blast` | `0xFDA9BEA1D416F987` | Blast |
| `blazer4` | `0xF72D33977C9E3BBB` | Street Blazer |
| `blista2` | `0x2C2AED8CDC208C27` | '85 Blista |
| `bmx` | `0x70D54E4D43616BCB` | BMX |
| `bobcatxl` | `0x5003005B5D442414` | '84 Bobcat XL |
| `bogan` | `0xF2AE22B4FF884488` | Bogan |
| `bombora` | `0xC82C4ABAAC7897A2` | Bombora |
| `boxville` | `0xEFBDE46D13A6E565` | Boxville |
| `brigade` | `0x813B4B530E463889` | Brigade |
| `buccaneer` | `0x5E9E7A5F19DC7A1A` | '65 Buccaneer |
| `buffalo` | `0x4A107770FE63D53A` | '07 Buffalo |
| `buffalo6` | `0x006FB8715D528CAE` | '19 Buffalo |
| `bulldozer` | `0xDB4399E43A1C19DE` | Bulldozer |
| `burrito` | `0x6D2E53BDC0867BE1` | '98 Burrito |
| `bus2` | `0x684A6B97B6B0AC27` | Bus |
| `bus2_dmg` | `0x04183F18C5BB63B7` | (no label) |
| `bus2_frag` | `0x8B94586263CA99C1` | (no label) |
| `buzzard` | `0x964E35F77D2E6F77` | Buzzard |
| `caddy` | `0x7859CDC26928CE2D` | Caddy |
| `caddy2` | `0xB961DE72C18EDF77` | '82 Caddy |
| `calder` | `0x7929BE798B1D0469` | Calder |
| `caracara4x4` | `0x72FF33CB56CBAFCB` | Caracara 4x4 |
| `carbonizzare` | `0xAB50F48174204E80` | Carbonizzare |
| `carbonrs` | `0x736D06980A834213` | Carbon RS |
| `cargobob` | `0x27169B29EB40B641` | Cargobob |
| `cavalcade3` | `0xE10EC77986103679` | Cavalcade XL |
| `chavosxs` | `0x08B52B6B0C6D8F2C` | Chavos XS |
| `cheetah2` | `0xA7F6AF9F0637077C` | '95 Cheetah |
| `chino` | `0x6B51DDE796318472` | '65 Chino |
| `clarion` | `0xE8C66FF6F335D9C2` | Clarion |
| `cliffhanger` | `0x0664E3ECEF2012C2` | '72 Cliffhanger |
| `coach` | `0x49BCB0CD2D5CEE43` | Dashound |
| `coastguard` | `0x12AD0BECCB5DE87C` | Garda |
| `comet7` | `0xF061C09618DF81F2` | Comet S2 |
| `cometretro` | `0xD13C87879EDBAE35` | '88 Comet |
| `contender` | `0xDEAC79748CD8CB2C` | Contender |
| `coquette` | `0xEAAF21F38026627D` | Coquette |
| `coquette2` | `0xD71B36A1BD18A62C` | '64 Coquette |
| `coquette4` | `0x96F79E5E3405B7E9` | Coquette D10 |
| `crake` | `0x785D0AEFE4DFABBB` | Crake |
| `crane` | `0xF93024C990FA5BEE` | CR5013 |
| `crawler` | `0xAEBBE86DFF3FAC68` | '82 Crawler |
| `cretacean` | `0xEB823EA1DAEE0460` | Cretacean |
| `cruiser` | `0xC90B5928E300DA7F` | Cruiser |
| `crusher` | `0x475005FA83394E3E` | Crusher |
| `cypher` | `0x321B763D05866BAD` | Cypher |
| `declasse500` | `0xB9B9435DF4F32CE5` | '55 Bobcat 500 |
| `devanity` | `0xE0E74980BEB45423` | '59 Devanity |
| `deviant` | `0xA6476A758597B199` | '72 Deviant |
| `dibnah` | `0x253F459366E7DC59` | Dibnah |
| `digger` | `0xC5D7B9CD1CA9D5DE` | (no label) |
| `dinghy` | `0xCA0D7CD291657C2A` | Como |
| `dodo` | `0xAFBE251620DAF34D` | Dodo |
| `dominator` | `0x01A1AE9AB2380F78` | Dominator |
| `dominator7` | `0xC9B18CF6B7CCF553` | Dominator ASP |
| `dominator9` | `0x72D7BF7ED381CA0C` | Dominator GT |
| `dominatorbuggy` | `0x10B562DEC1E138AA` | '67 Dominator Buggy |
| `dominatorclassic` | `0x5C47104599AA0B25` | '65 Dominator |
| `dorado` | `0x109C27150483CB0F` | Dorado |
| `double` | `0xBBE573F0B7DA49A8` | Double-T |
| `drafter` | `0x23C17EE8ED35894A` | 8F Drafter |
| `dubsta` | `0x2E0B7176D1978A5C` | Dubsta |
| `dump` | `0x14A504B2366C4081` | Dump |
| `duster` | `0xA44599A225B944EE` | Duster |
| `duster2` | `0x01707A893E970344` | 300-H |
| `dzy200` | `0xA63BAA8E11CBBCFF` | DZY 200 |
| `dzy80` | `0x82626DC593D0A997` | DZY 80 |
| `eboost` | `0x8EA8FC103C513F9A` | FAN-E |
| `elegy` | `0xD3A19CECE719C563` | '90 Elegy |
| `emerus` | `0x9132B1FA6B156C7C` | Emerus |
| `emperor` | `0x8DB3B5E206EACA67` | '85 Emperor |
| `enduro` | `0xC63881012176A9D4` | '72 Enduro |
| `erode` | `0x80E3E11FE143AFD4` | Erode |
| `esskey` | `0x87B6C9B709DD0B2F` | Esskey |
| `fcr` | `0xC7F646CD87F9A2F4` | FCR 1000 |
| `feroci` | `0x096412BE222F408B` | '98 Feroci |
| `firetruk2` | `0x9F174535F0776A5B` | Pumper |
| `flatdeck` | `0xC5BD523449A93C6F` | Flatdeck |
| `forklift` | `0x1E24E10BAA8F013A` | Lifta |
| `fortune` | `0x14B868D41CBF2B96` | Fortune |
| `fr36` | `0xD8AD81C94214C243` | FR36 |
| `freight` | `0x9C1EF98E53D915CF` | Freight Train |
| `freightcar` | `0x9D6CE81487AAFE39` | Freight Car |
| `freightgrain` | `0x64784D26585B4C19` | Freight Container |
| `freighttrailer` | `0x1D8B67FC5923E749` | (no label) |
| `furia` | `0x53A3F4AE497E0C3B` | Furia |
| `furrowtc2350` | `0xEF09B242B682B9A9` | (no label) |
| `futo` | `0x4C4015FEB328AF2C` | '85 Futo |
| `ganado` | `0x65A46D35B8A9CFAD` | '70 Ganado |
| `gauntlet4` | `0x1E4C5B339626C217` | Gauntlet Hellfire |
| `gauntlet5` | `0x89A0FB6C8537830E` | '69 Gauntlet Custom |
| `golfcarthotrod` | `0xB59FFDA014CF5C1A` | '32 Golfer |
| `graintrailer` | `0xE629C6719A92536F` | (no label) |
| `granger` | `0x1226EFAFEE3CCE80` | Granger |
| `granger3600lx` | `0xEAA63C6E490A96D5` | Granger 3600LX |
| `gresleyxt` | `0x879E06ECBD2569E2` | Gresley XT |
| `greta` | `0x1A57DBC37E9F7092` | Greta |
| `grouse` | `0xD9B8ECE077B55D68` | '92 Grouse |
| `growler` | `0x45F41128D3E3CCE2` | Growler |
| `guardiantx2` | `0xA3BA78A119B73731` | Guardian TX2 |
| `hauler` | `0xA2D98D0BFF75BABB` | Hauler |
| `hellion` | `0xFDF0D712CD97F52C` | '95 Hellion |
| `hemming` | `0x743D62FABE07D567` | Hemming |
| `hermes` | `0xD15B07BA93B816BD` | '50 Hermes |
| `hustler` | `0x2F81C06CC0A606B0` | '32 Hustler |
| `impaler5` | `0xA8F68CE7E46E0D83` | '95 Impaler SZ |
| `impaler6` | `0x263BED25BE0A4AFA` | '80 Impaler |
| `infernus2` | `0x541613F9417C82BA` | '96 Infernus |
| `inflatableflamingo` | `0x3B2B126772B99471` | Inflatable Flamingo |
| `inflatabletowring` | `0xB65A13C589DAA389` | (no label) |
| `intruder` | `0xF859BABFBA9680C7` | Intruder |
| `iota` | `0x585D8E38D55ED8B4` | Iota |
| `italirsx` | `0xFC18EF4CCE88602D` | Itali RSX |
| `jet` | `0x719E595BD68E4625` | 020 |
| `jet2` | `0xC4B9356855245200` | 015A |
| `journey` | `0x21D5061307A28EDC` | '78 Journey |
| `jubilee` | `0xDFEDAFE6AF0544CA` | Jubilee |
| `jugular` | `0x910B1F8191B0BE04` | Jugular |
| `kamacho` | `0x42DC813EB4C33611` | Kamacho |
| `kayak` | `0x590417B30B283C70` | Kayak |
| `landstalker2` | `0x0969E976D376E60B` | Landstalker XL |
| `lasso` | `0xEBFC100021CE01E2` | '90 Lasso |
| `lazer` | `0x6C0088BE0B1440A1` | P-996 LAZER |
| `lectro` | `0x3E6C5CF47EB6609D` | Lectro |
| `lombike` | `0x51FE21298AB08763` | Lombike |
| `lowline` | `0xE72C86983FEF4C16` | Lowline |
| `lurepredator` | `0x4788466D317AC90C` | (no label) |
| `mallard` | `0xF9C61F0E90752BED` | Mallard |
| `mambagt` | `0x7BC49229355A3150` | '64 Mamba GT |
| `mammatus` | `0x67A1CBFE0ADDFD54` | Mammatus |
| `manana` | `0x3FF96578A9E94CCE` | '77 Manana |
| `manchez` | `0x502184DCCEADEC47` | Manchez |
| `marquis` | `0xBACEFD457E065833` | Marquis |
| `marshall` | `0x218ED6596DF2B209` | Marshall |
| `maverick` | `0x7261F9EAA39B720E` | Maverick |
| `mb210` | `0x449A8943A9DA8B26` | MB2-10 |
| `meritlx` | `0xD955DFF62D34D472` | '20 Impaler |
| `mesa` | `0xBFB1B6CF400D352A` | Mesa |
| `metromule` | `0xFC6D3606FCE5C4B4` | Metromule |
| `metrotrain2` | `0x0D9CA116D9C1B64A` | (no label) |
| `minivan` | `0xAFB9906D03F76A66` | Sojourn |
| `mobilityscooter` | `0x3CBD42C50F146E14` | (no label) |
| `model` | `0xKEY64` | display_name |
| `montagne` | `0xAB8A9425D879B1C4` | Montagne |
| `montagnepu` | `0xF8725D4D916C3935` | Montagne Pickup |
| `montagnexl` | `0xA50F1E0137DD851F` | Montagne XL |
| `moocher` | `0x071F190F26C024CC` | '83 Moocher |
| `muckspreader` | `0xF3482F1C2BBA4F6F` | (no label) |
| `mule` | `0x2E5F37F8732E594F` | Mule |
| `neon` | `0xE37CF089BDAFE9F0` | Neon |
| `nepa` | `0x32C29D59D28ACF7A` | Nepa |
| `nightblade2` | `0xA31EFFE428B7274C` | Nightblade |
| `nimbe` | `0xA4E829B7E368EF47` | Nimbe |
| `nimbus` | `0xE083106878133705` | Nimbus |
| `outlaw` | `0x047F7E807B407545` | Outlaw |
| `packer` | `0xD9DFB2A33DCC6CD0` | Packer |
| `paragon` | `0xD97CB42A0C5CC67D` | Paragon |
| `parkland` | `0xB0BE6E84D970FC62` | '71 Parkland |
| `patriot3` | `0x4F973E5E23201EB3` | '92 Patriot |
| `penumbra` | `0xF213540D1A44A7F7` | Penumbra |
| `penumbraff` | `0xAB82B7E169E2278E` | '97 Penumbra FF |
| `phantom3` | `0xEFA16C1FC306C197` | '81 Phantom Custom |
| `phoenix` | `0x7D409A35DAD5745B` | '77 Phoenix |
| `picador` | `0x0BF60E4074345147` | '72 Picador |
| `pmp700` | `0x3907B800D6180FB1` | PMP 700 |
| `polmav` | `0x58FC7079F9A30ABA` | Police Maverick |
| `pontoon` | `0x786497C08FD081F8` | Pontoon |
| `primo` | `0x334A71C4C0F2E29E` | Primo |
| `pulsebike` | `0x036FE6FD0A3959A0` | Pulsebike |
| `quadtrailer` | `0x2E6077A8514A5F6C` | Quad Trailer |
| `ragno` | `0x5CC62112F58B4E42` | Ragno |
| `raiden` | `0xF2126B1FE8E6E83C` | Raiden |
| `rancher` | `0xFDC2384703533C75` | '86 Rancher |
| `rebel` | `0xE6D023B848F1A02C` | '84 Rebel |
| `reblagts` | `0x98DF87F7F6F8963D` | Rebla GTS |
| `reclaimer` | `0x2C53994D504CB073` | Reclaimer |
| `reclaimerclassic` | `0x272CFEA2B47C0A26` | '70 Reclaimer |
| `rentalbus` | `0x8FDCF2BD589C7CA0` | (no label) |
| `rhino` | `0x833F7939ECB6A4E3` | Rhino Tank |
| `rhode` | `0x9B5FFA9D722EF2D7` | Rhode |
| `riata` | `0x1798B68C10F9C5D6` | Riata |
| `riataclassic` | `0xFD9FB6022CD2E727` | '70 Riata |
| `ridgway` | `0x4F0A932DE35A0E73` | Ridgway |
| `riot` | `0x0BB9FDEFC4BDE3DB` | Police Riot |
| `ripley` | `0x61E7A0A5901B7F5C` | Ripley |
| `rubble` | `0xA8E5B3B75595F855` | Rubble |
| `ruiner` | `0xFD7543F31248CA3A` | '82 Ruiner |
| `rumpo` | `0xF1F7FF01F23FE089` | Rumpo |
| `sanchez` | `0x10D323D555AC74DB` | Sanchez |
| `sandking_4dr` | `0x5414B212485DF7C9` | Sandking XL |
| `sandkingxt` | `0x0BC314DB3E5FF14F` | Sandking XT |
| `schafter3` | `0x503D4B6178ED53FF` | Schafter V12 |
| `schafters` | `0xFC18BB001EEEAB2F` | Schafter S |
| `schutzen` | `0x2334AD44ED971FF4` | Schutzen |
| `scorcher` | `0xB8A9409BD69C586C` | Scorcher |
| `seacab` | `0x00408EADCA42BEF4` | Seacab |
| `seaenchantress` | `0x1D607A69053F1E1D` | Sea Enchantress |
| `seashark` | `0x22E9AE3CD4DC5EFF` | Seashark |
| `seasparrow` | `0xA71A14DE62ABC578` | Sea Sparrow |
| `sedna` | `0x5C11A6E01395A464` | Sedna |
| `sentinelclassic2` | `0x4956E53AFB9AE09A` | '85 Sentinel |
| `sfb1000` | `0x074C429DDE950BC5` | SFB 1000 |
| `shamal` | `0xA12D0ADFB58E0BC1` | Shamal |
| `shasa` | `0x59428F74A4FF74E6` | Shasa |
| `shifter` | `0x72B512241F9BB986` | Shifter |
| `shuttle` | `0xC38702A78B32861B` | Shuttle |
| `skivvy` | `0xAF87F68524660D3C` | L20S |
| `slamvan` | `0xC5101D817A676095` | '56 Slamvan |
| `sovereign107` | `0x9E726DFFC8D22DEC` | Sovereign 107 |
| `speeder700gt` | `0xEED924E131E0F119` | 700 GT |
| `speedo` | `0xFBE64412FD712CE6` | Speedo |
| `sprayer` | `0x87B4C6DC5B0F23AE` | Sprayer |
| `spreader` | `0x93081C85322F5E40` | Spreader |
| `spritz` | `0xCECE28CC3ED61D3E` | Spritz |
| `squalo` | `0x1894B0C683E7E218` | Squalo |
| `stallion` | `0x48AE8B3AD2BCF538` | '68 Stallion |
| `stanier` | `0x72373068D9E0599E` | '98 Stanier |
| `stanier55` | `0xE5735C4129014981` | '55 Stanier |
| `stanierg2` | `0xBF0A70C52349C98F` | Stanier G2 |
| `stockade` | `0xBD6121AD56729DC4` | '99 Stockade |
| `sugoi` | `0x370BE17E0B6B7ED5` | Sugoi |
| `sultan` | `0x17E47FD641C94862` | Sultan |
| `sungrazer` | `0x4491DD0C59FF2889` | '61 Sungrazer |
| `supervolito` | `0x1B71D2901009EB57` | (no label) |
| `swamp` | `0x1064EA864C37F874` | (no label) |
| `swift` | `0x82DB2B6C2C21A79A` | Swift |
| `taco` | `0x17CBD2686317A450` | Taco Van |
| `tailgater2` | `0x973E6181F0D879DD` | Tailgater S |
| `tankercar` | `0xDDED95FD84DEC483` | TR5000 |
| `tao` | `0xFA7E8F53297907DC` | Tao |
| `telehandler` | `0xE335F1738A073FEB` | TH42 Telehandler |
| `tempesta` | `0xC5DFEB180225A12A` | Tempesta |
| `thrax` | `0x98616824B640027A` | Thrax |
| `tiptruck` | `0x81641535832FBD74` | D7700 |
| `torlan` | `0x132AA45AE110FEDB` | Torlan |
| `toros` | `0xA01897A6CC17886A` | Toros |
| `towtruck` | `0x3F0D910B190DB6FC` | '80 Yankee |
| `tractor2` | `0x384976E3228FB145` | '99 Fieldmaster |
| `traileradvert` | `0x812159B63354BDF5` | (no label) |
| `trailerbaggage1` | `0x95419D130DB9CFC8` | (no label) |
| `trailerbaggage2` | `0x5206C866C9A12887` | (no label) |
| `trailerboats1` | `0xC6046E50D9AAB079` | (no label) |
| `trailerboats2` | `0xB237161F01B3A9AD` | (no label) |
| `trailerboats3` | `0x3D4C96A3B2BD14FE` | Trailer |
| `trailerboats4` | `0x5E5E5958D4AD69D2` | (no label) |
| `trailerboats5` | `0xE9C20F736C4ECA84` | (no label) |
| `trailerbox` | `0x8AB3B730A31FA764` | Trailer |
| `trailercar` | `0x1AE7FB9402B19C09` | Trailer |
| `trailerfood` | `0xC7D11853C8F8DDBD` | Trailer |
| `trailerfuel` | `0x4B07DB8965F39AB4` | Trailer |
| `trailergenerator` | `0x482842F930E9CB85` | (no label) |
| `trailergooseneck` | `0x524EE43F28963650` | (no label) |
| `trailerjetfuel` | `0xDB8CB92A4CBA3353` | (no label) |
| `trailerlivestock` | `0x590D9A862B150F3B` | (no label) |
| `trailermotorbike` | `0xDDAEB6DEB3F0CBDA` | (no label) |
| `trailers` | `0xFE29572E616C25AD` | (no label) |
| `trailersmall` | `0x7D26ACDBD3BCB481` | (no label) |
| `trailersmoker` | `0xFD51227D82ADB62F` | (no label) |
| `trailertip` | `0x8FFF5E427EB5B1CE` | Trailer |
| `traileruld1` | `0x8970C692A0DAE75C` | Trailer |
| `traileruld2` | `0x15A062E3FD993486` | Trailer |
| `trailerwyman` | `0x7B4E1D9F1CB85552` | (no label) |
| `train` | `0xB93E52D4DD9036FF` | AML 205 |
| `traincar2` | `0x2B33B0680B745963` | AML C2 |
| `transgressor` | `0x72439F02BA1A9AC3` | (no label) |
| `tribike` | `0xC6886898E7AAE4AF` | Aerobike |
| `trotter` | `0x2559BA9E0E35B891` | '95 Trotter |
| `tulip` | `0x3D45E1E69EC09232` | '72 Tulip |
| `tulip2` | `0x606B327520962239` | '78 Tulip M-100 |
| `valkyrie` | `0x8BE72B3190F3264E` | Valkyrie |
| `vamos` | `0x4D2A4F546914F0A4` | '74 Vamos |
| `vectre` | `0xCAD62DB35E82D608` | Vectre |
| `verus` | `0x4B82320CC5293143` | Verus |
| `vigero3` | `0x30034415462A23E1` | Vigero ZX Convertible |
| `vitello` | `0xB6D4DCD1E5ACCBE0` | Vitello |
| `vivanite` | `0xBCAF15C845737BDD` | Vivanite |
| `volatus` | `0xD1AC77F0E14DBC67` | Volatus |
| `voyager` | `0x2D3AD15FD56BCBC0` | Voyager |
| `vstr` | `0xFD47A5EC186F2E11` | V-STR |
| `walton` | `0xB74B3DC9EF39491E` | '81 Walton |
| `wastelander` | `0x37BBC46694970469` | Wastelander |
| `wheelchair` | `0x7F6580222551992E` | Wheelchair |
| `willard` | `0xB30F87FE30CA5AC0` | Willard |
| `windsor2` | `0xE35F4C932B2E9C3F` | Windsor Drop |
| `woodland` | `0x78BDE0055076A5DE` | '85 Woodland |
| `wymankitcar` | `0x4D7D198C1208432D` | Kit Car |
| `xls` | `0x4BAA0F622BBAB2AD` | XLS |
| `yakuruna` | `0x13BE53D008CE965F` | Yakuruna |
| `yosemite` | `0x3A3B70BC9FAEDEE9` | '67 Yosemite |
| `yosemite1500` | `0x896C98E9E590C2EB` | Yosemite 1500 |
| `youga2` | `0x9694FFEC76339500` | '74 Youga |
| `yougaxl` | `0x96E180FBD7265F71` | '79 Youga XL |
| `zion2` | `0x460AE9E4BC7992D1` | APOC |
| `zombieb` | `0xABC6A0AF403D7B74` | Zombie Bobber |
| `zorrusso` | `0xE2DB600C92AC9F01` | Zorrusso |
