// On the server a player's ped is the player id and every other entity is its network id.

interface AmericasmCompat {
  readonly Callback: AmericasmCompatCallback;
  /** The ids of the connected players, in order. */
  GetPlayers(this: void): number[];
  GetPlayerIdentifier(this: void, playerId: number | string): string | undefined;
  GetPlayerIdentifiers(this: void, playerId: number | string): string[];
  IsAceAllowed: typeof IsAceAllowed;
  TriggerLatentClientEvent: typeof TriggerLatentClientEvent;
}

interface AmericasmCompatCallback {
  /** Registers a callback that clients can call. */
  register(
    this: void,
    name: string,
    handler: (this: void, playerId: number, ...args: any[]) => any
  ): boolean;
}

/** Event arguments that were packed once, to send them to several players. */
interface AmericasmPackedArguments {
  readonly args: Record<string, unknown>;
  /** Always 0: the arguments are not turned into bytes. */
  len(): number;
}

interface AmericasmMsgpack {
  pack_args(this: void, ...args: any[]): AmericasmPackedArguments;
  unpack_args(this: void, payload: AmericasmPackedArguments): LuaMultiReturn<any[]>;
}

declare const msgpack: AmericasmMsgpack;

/** Triggers a client event with arguments from `msgpack.pack_args`. */
declare function TriggerClientEventInternal(
  this: void,
  eventName: string,
  target: number | string,
  payload: AmericasmPackedArguments,
  length?: number
): void;

/** Triggers a client event at once. The bandwidth limit is ignored. */
declare function TriggerLatentClientEvent(
  this: void,
  eventName: string,
  target: number | string,
  bytesPerSecond: number,
  ...args: any[]
): boolean;

/** Does nothing: voice channels need no setup. */
declare function MumbleCreateChannel(this: void, channel: number): void;

/** Changes the model of a player and saves it with the character. */
declare function SetPlayerModel(
  this: void,
  playerId: number | string,
  model: number | string
): boolean;

/** Changes a clothing slot of a player's ped and saves it with the character. */
declare function SetPedComponentVariation(
  this: void,
  ped: number,
  componentId: number,
  drawableId: number,
  textureId?: number,
  paletteId?: number
): boolean;

/** Changes a head overlay of a player's ped and saves it with the character. */
declare function SetPedHeadOverlay(
  this: void,
  ped: number,
  overlayId: number,
  index: number,
  opacity?: number
): boolean;

/** Changes the hair color of a player's ped and saves it with the character. */
declare function SetPedHairColor(
  this: void,
  ped: number,
  colorId: number,
  highlightColorId?: number
): boolean;

/** The number of connected players. */
declare function GetNumPlayerIndices(this: void): number;

/** The id of a player by position in the player list, from 0. */
declare function GetPlayerFromIndex(this: void, index: number): string | undefined;

/** The name in the player's state bag, the character's name, or `Player <id>`. */
declare function GetPlayerName(this: void, playerId: number | string): string | undefined;

/** The ped of a player: the player id, or 0 when it is not valid. */
declare function GetPlayerPed(this: void, playerId: number | string): number;

/** The address of a player. Nil unless the server sets `script_player_ips = true`. */
declare function GetPlayerEndpoint(this: void, playerId: number | string): string | undefined;

/** Always 0. */
declare function GetPlayerPing(this: void, playerId: number | string): number;

/** Not supported: prints a warning once and returns nil. */
declare function GetPlayerToken(this: void, playerId: number | string, index: number): undefined;

/** Always 0. */
declare function GetNumPlayerTokens(this: void, playerId: number | string): number;

/** Whether a player has an ACE permission. */
declare function IsAceAllowed(this: void, playerId: number | string, object: string): boolean;

/**
 * Runs a console command. Only `add_ace`, `remove_ace`, `add_principal`, `remove_principal`, `set`,
 * `setr` and `sets` work.
 */
declare function ExecuteCommand(this: void, command: string): boolean;

/**
 * The position of a player or vehicle. Other entities give the position where they were created,
 * unknown ones the origin.
 */
declare function GetEntityCoords(this: void, entity: number): AmericasmVector3;

/** Teleports a player. Other entities are not supported and give nil. */
declare function SetEntityCoords(
  this: void,
  entity: number,
  x: number,
  y: number,
  z: number,
  isAlive?: boolean,
  isDead?: boolean,
  hasRagdoll?: boolean,
  isAreaCleared?: boolean
): boolean | undefined;

/** The heading in degrees, 0 to 360. */
declare function GetEntityHeading(this: void, entity: number): number;

/** Turns a player, in degrees. Other entities are not supported and give nil. */
declare function SetEntityHeading(this: void, entity: number, heading: number): boolean | undefined;

/** The rotation in degrees. Only `z`, from -180 to 180, is ever set. */
declare function GetEntityRotation(
  this: void,
  entity: number,
  rotationOrder?: number
): AmericasmVector3;

/** The health of a player, or of a ped that this resource created. */
declare function GetEntityHealth(this: void, entity: number): number;

/** Sets the health of a player, or of a ped that this resource created. Others give nil. */
declare function SetEntityHealth(this: void, entity: number, health: number): boolean | undefined;

/**
 * Creates a vehicle and returns it, or 0. Needs the `entity_spawn` capability.
 * @param heading - Radians, as in `SpawnServerVehicle`.
 */
declare function CreateVehicle(
  this: void,
  model: number | string,
  x: number,
  y: number,
  z: number,
  heading?: number,
  isNetworked?: boolean,
  isMissionEntity?: boolean
): number;

/**
 * Creates a vehicle and returns it, or 0. Needs the `entity_spawn` capability.
 * @param heading - Radians, as in `SpawnServerVehicle`.
 */
declare function CreateVehicleServerSetter(
  this: void,
  model: number | string,
  type: string,
  x: number,
  y: number,
  z: number,
  heading?: number
): number;

/**
 * Creates a ped and returns it, or 0. Needs the `entity_spawn` capability.
 * @param heading - Radians, as in `SpawnServerPed`.
 */
declare function CreatePed(
  this: void,
  pedType: number,
  model: number | string,
  x: number,
  y: number,
  z: number,
  heading?: number,
  isNetworked?: boolean,
  isScriptHostPed?: boolean
): number;

/** Creates an object and returns it, or 0. Needs the `entity_spawn` capability. */
declare function CreateObject(
  this: void,
  model: number | string,
  x: number,
  y: number,
  z: number,
  isNetworked?: boolean,
  isMissionEntity?: boolean,
  isDoor?: boolean
): number;

/** The same as `CreateObject`. */
declare const CreateObjectNoOffset: typeof CreateObject;

/** Deletes an entity that this resource created. */
declare function DeleteEntity(this: void, entity: number): boolean;

/** Whether an entity is a connected player or was created by this resource. */
declare function DoesEntityExist(this: void, entity: number): boolean;

/** 1 for a ped, 2 for a vehicle, 3 for an object, or 0. */
declare function GetEntityType(this: void, entity: number): number;

/** The model that the entity was created with, or 0. */
declare function GetEntityModel(this: void, entity: number): number | string;

/** The entity with a network id: the same number. */
declare function NetworkGetEntityFromNetworkId(this: void, netId: number): number;

/** The network id of an entity: the same number. */
declare function NetworkGetNetworkIdFromEntity(this: void, entity: number): number;

/** The routing bucket of a player, or the one that this resource set for an entity. */
declare function GetEntityRoutingBucket(this: void, entity: number): number;

/** Does nothing: entities always have a state bag. */
declare function EnsureEntityStateBag(this: void, entity: number): void;

/** The plate of a vehicle, or an empty string. */
declare function GetVehicleNumberPlateText(this: void, vehicle: number): string;

/** Sets the plate of a vehicle for every client. */
declare function SetVehicleNumberPlateText(this: void, vehicle: number, text: string): boolean;

/** Sets the dirt of a vehicle for every client, 0 to 15. */
declare function SetVehicleDirtLevel(this: void, vehicle: number, level: number): boolean;

/** The vehicles that the server knows and the ones that this resource created. */
declare function GetAllVehicles(this: void): number[];

/** The peds of every player and the ones that this resource created. */
declare function GetAllPeds(this: void): number[];

/** The objects that this resource created. */
declare function GetAllObjects(this: void): number[];

/** The vehicle that a player sits in, or 0. The last vehicle is not known. */
declare function GetVehiclePedIsIn(this: void, ped: number, isLastVehicle?: boolean): number;

/** The player in a seat, or 0. Seat -1 is the driver, 0 the front passenger. */
declare function GetPedInVehicleSeat(this: void, vehicle: number, seat: number): number;

/** Whether a ped belongs to a connected player. */
declare function IsPedAPlayer(this: void, ped: number): boolean;

/** Not supported: prints a warning once. */
declare function SetRoutingBucketPopulationEnabled(
  this: void,
  bucket: number,
  isEnabled: boolean
): void;

/** Not supported: prints a warning once. */
declare function SetRoutingBucketEntityLockdownMode(this: void, bucket: number, mode: string): void;

/** Not supported: prints a warning once and returns nil. */
declare function LoadResourceFile(this: void, resourceName: string, fileName: string): undefined;

/** Not supported: prints a warning once and returns false. */
declare function SaveResourceFile(
  this: void,
  resourceName: string,
  fileName: string,
  content: string,
  length?: number
): boolean;
