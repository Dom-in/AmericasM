/** A database row by column name. A column that is NULL is `undefined`. */
type AmericasmDbRow = Record<string, string | number | undefined>;

interface AmericasmMySqlResult {
  affectedRows: number;
  changedRows: number;
  insertId: number;
}

/**
 * Receives the answer of an HTTP request. `status` is 0 and `error` says why when there was no
 * answer; `error` is `HTTP <code>` for 4xx and 5xx.
 */
type AmericasmHttpCallback = (
  this: void,
  status: number,
  body: string | undefined,
  headers: Record<string, string> | undefined,
  error: string | undefined
) => void;

interface AmericasmSoundOptions {
  /** 0 to 1, 1 by default. */
  volume?: number;
  loop?: boolean;
  /** Seconds, up to 30. */
  fadeIn?: number;
}

/** Wardrobe slots count from 1; 0 removes the item. */
interface AmericasmAppearance {
  /** Ped model hash or name. */
  model?: number | string;
  hair?: number;
  hairColor?: number;
  beard?: number;
  eyebrows?: number;
  top?: number;
  pants?: number;
  shoes?: number;
  accessories?: number;
  hat?: number;
  glasses?: number;
  undershirt?: number;
}

interface AmericasmVehicleOptions {
  plate?: string;
  /** RGB as one number, for example `0xff0000`. */
  color_primary?: number;
  /** RGB as one number, for example `0xff0000`. */
  color_secondary?: number;
  /** 0 to 1000. */
  body_health?: number;
  /** 0 to 1000. */
  engine_health?: number;
  locked?: boolean;
  owner_identity?: string;
  routing_bucket?: number;
  /** Keeps the vehicle when the resource stops. */
  persist?: boolean;
}

interface AmericasmPropOptions {
  frozen?: boolean;
  routing_bucket?: number;
  /** Keeps the prop when the resource stops. */
  persist?: boolean;
  meta_json?: string;
}

/** The health options need the `ped_damage` capability. */
interface AmericasmPedOptions {
  routing_bucket?: number;
  frozen?: boolean;
  invincible?: boolean;
  scenario?: string;
  meta_json?: string;
  max_health?: number;
  health?: number;
  death_seconds?: number;
}

/** Holds a connecting player back while the server decides. */
interface AmericasmDeferrals {
  defer(this: void): void;
  /** Shows the player a message while they wait. */
  update(this: void, message: string): void;
  /** Lets the player in, or refuses them when there is a reason. */
  done(this: void, reason?: string): void;
}

interface AmericasmWeaponDamage {
  hitGlobalId: number;
  hitGlobalIds: number[];
  weaponType: number;
  weaponDamage: number;
  hitComponent: number;
  damageType: number;
  willKill: boolean;
}

interface AmericasmExplosion {
  posX: number;
  posY: number;
  posZ: number;
  explosionType: number;
  damageScale: number;
  cameraShake: number;
  isAudible: boolean;
  isInvisible: boolean;
}

interface AmericasmWeaponDrop {
  weaponHash: number;
  ammo: number;
  attachments: number[];
  x: number;
  y: number;
  z: number;
  ownerId: number;
}

/** A weapon that lies on the ground. */
interface AmericasmGroundWeapon extends AmericasmWeaponDrop {
  dropId: number;
  expiresAtMs: number;
}

interface AmericasmShot {
  source: number;
  weaponHash: number;
  x: number;
  y: number;
  z: number;
  hit: boolean;
  victimId?: number;
  /** Shots since the last event. */
  count: number;
}

interface AmericasmBuiltinEvents {
  /**
   * A player is connecting. Use the deferrals to hold or refuse them; `source` is their id.
   * `identity` is their verified `cta:<hex>` identity. Cancellable.
   */
  playerConnecting: (
    this: void,
    name: string,
    setKickReason: (this: void, reason: string) => void,
    deferrals: AmericasmDeferrals,
    identity: string
  ) => void;
  /** A player has fully joined. */
  playerJoining: (this: void, source: number, name: string) => void;
  /** A player left or was kicked. */
  playerDropped: (this: void, source: number, reason: string) => void;
  /** The server confirmed a player death. */
  playerDied: (
    this: void,
    victimId: number,
    killerId: number,
    weaponHash: number,
    x: number,
    y: number,
    z: number
  ) => void;
  /** A player hit another player. Cancel to block the damage. Cancellable. */
  OnWeaponDamage: (
    this: void,
    attacker: number,
    victim: number,
    weaponHash: number,
    damage: number,
    hitBone: number
  ) => void;
  /** `OnWeaponDamage` with its details in a table. Cancellable. */
  weaponDamageEvent: (this: void, sender: number, data: AmericasmWeaponDamage) => void;
  /** A client wants to create an entity. Cancel to refuse it. Cancellable. */
  OnEntityCreating: (
    this: void,
    source: number,
    entityType: string,
    modelHash: number,
    x: number,
    y: number,
    z: number
  ) => void;
  /** A client caused an explosion. Cancel to stop it. Cancellable. */
  explosionEvent: (this: void, sender: number, data: AmericasmExplosion) => void;
  /** Anti-cheat flagged a player. */
  OnSuspiciousAction: (
    this: void,
    source: number,
    category: string,
    details: string,
    strikes: number
  ) => void;
  /** A player is about to drop a weapon. Cancel to keep it in their hands. Cancellable. */
  OnWeaponDrop: (
    this: void,
    source: number,
    data: AmericasmWeaponDrop & { reason: string }
  ) => void;
  /** A weapon was dropped on the ground. */
  weaponDropped: (
    this: void,
    source: number,
    data: AmericasmGroundWeapon & { reason: string }
  ) => void;
  /** A player is about to pick up a weapon. Cancel to refuse it. Cancellable. */
  OnWeaponPickup: (this: void, source: number, data: AmericasmGroundWeapon) => void;
  /** A weapon was picked up. */
  weaponPickedUp: (this: void, source: number, data: AmericasmGroundWeapon) => void;
  /** A player fired. Coalesced to about 10 per second per player. */
  'americasm:shotFired': (this: void, source: number, data: AmericasmShot) => void;
  /** A player sent an event more often than `SetNetEventRateLimit` allows. */
  onNetEventRateLimited: (this: void, player: number, eventName: string) => void;
  /** A resource's settings were changed in the panel. */
  onResourceConfigChanged: (
    this: void,
    resourceName: string,
    values: Record<string, unknown>
  ) => void;
  /** A player hit a server ped of this resource (needs the `ped_damage` capability). */
  pedDamaged: (
    this: void,
    netId: number,
    attacker: number,
    weaponHash: number,
    damage: number,
    remaining: number,
    lethal: boolean
  ) => void;
  /** A server ped of this resource died. */
  pedDied: (this: void, netId: number, killer: number, weaponHash: number) => void;
  /** A WebSocket opened by this resource connected. */
  onWebSocketOpen: (this: void, id: number) => void;
  /** A message arrived on one of this resource's WebSockets. */
  onWebSocketMessage: (this: void, id: number, data: string, isBinary: boolean) => void;
  /** A WebSocket of this resource failed. */
  onWebSocketError: (this: void, id: number, message: string) => void;
  /** A WebSocket of this resource closed (1006 when the link dropped). */
  onWebSocketClose: (this: void, id: number, code: number, reason: string) => void;
}

declare function NotifyPlayer(
  this: void,
  playerId: number,
  notice: string | AmericasmNotice
): boolean;

declare function DbQuery(this: void, sql: string, params?: any[]): AmericasmDbRow[];

declare function MySqlExecute(
  this: void,
  sql: string,
  params?: any[] | Record<string, any>
): LuaMultiReturn<
  [rows: AmericasmDbRow[], columns: string[]] | [result: AmericasmMySqlResult, columns: undefined]
>;

declare function MySqlTransaction(
  this: void,
  list: [sql: string, params?: any[] | Record<string, any>][]
): boolean;

declare function SetPlayerAppearance(this: void, src: number, patch: AmericasmAppearance): boolean;

declare function PerformHttpRequest(
  this: void,
  url: string,
  callback: AmericasmHttpCallback,
  method?: string,
  body?: string,
  headers?: Record<string, string>
): LuaMultiReturn<[requestId: number, error: undefined] | [requestId: undefined, error: string]>;
declare function PerformHttpRequest(
  this: void,
  url: string,
  method?: string,
  body?: string,
  headers?: Record<string, string>
): LuaMultiReturn<[isQueued: boolean, message: string]>;

declare function SpawnServerVehicle(
  this: void,
  modelHash: number | string,
  x: number,
  y: number,
  z: number,
  heading: number,
  opts?: AmericasmVehicleOptions
): number;

declare function SpawnWorldProp(
  this: void,
  modelHash: number | string,
  x: number,
  y: number,
  z: number,
  heading: number,
  opts?: AmericasmPropOptions
): number;

declare function SpawnServerPed(
  this: void,
  modelHash: number | string,
  x: number,
  y: number,
  z: number,
  heading: number,
  opts?: AmericasmPedOptions
): number;

declare function PlayPlayerSound(
  this: void,
  source: number,
  file: string,
  opts?: AmericasmSoundOptions
): number | undefined;
