/**
 * The compat namespace of the compatibility resource, with the members that its README documents.
 * Extend the interface to use others.
 */
interface AmericasmCompat {
  readonly version: string;
  /** The resource that imports compat. */
  readonly resource: string;
  readonly IS_SERVER: boolean;
  /** The modes of `SetEntityOrphanMode`. */
  readonly EntityOrphanMode: {
    readonly DeleteWhenNotRelevant: 0;
    readonly DeleteOnOwnerDisconnect: 1;
    readonly KeepEntity: 2;
  };
  readonly GlobalState: AmericasmCompatStateBag;
  /**
   * Installs the compat globals that do not exist yet and returns their names. Call it once at
   * startup; converted resources do so by themselves.
   */
  InstallGlobals(this: void): string[];
  RegisterCommand(
    this: void,
    name: string,
    handler: (this: void, source: number, args: string[], rawCommand: string) => void,
    isRestricted?: boolean
  ): boolean;
  CreateThread(this: void, handler: (this: void) => void): boolean;
  Wait: typeof Wait;
  SetTimeout(this: void, milliseconds: number, handler: (this: void) => void): boolean;
  PlayerState: typeof Player;
  EntityState: typeof Entity;
  GetHashKey: typeof GetHashKey;
  /** Calls an export of another resource. Gives false and the problem when that fails. */
  SafeExport(
    this: void,
    resourceName: string,
    exportName: string,
    ...args: any[]
  ): LuaMultiReturn<[isCalled: boolean, result: any]>;
}

declare const Compat: AmericasmCompat;

/** A state bag with `get` and `set`. Assigning a key replicates it. */
interface AmericasmCompatStateBag extends AmericasmStateBag {
  /** For example `player:1`. */
  readonly bagName: string;
  /** Sets a key. It is replicated unless `isReplicated` is false. */
  set(key: string, value: any, isReplicated?: boolean): boolean;
  get(key: string): any;
}

interface AmericasmStateful {
  readonly state: AmericasmCompatStateBag;
}

/** The state bag of a player, by server id. */
declare function Player(this: void, playerId: number | string): AmericasmStateful;

/** The state bag of an entity, by network id. */
declare function Entity(this: void, netId: number | string): AmericasmStateful;

interface AmericasmCitizen {
  /**
   * Waits until a promise settles. Returns its value, or raises its rejection as an error. Call it
   * inside a thread: elsewhere a pending promise gives nil at once.
   */
  Await: {
    <Value>(this: void, promise: AmericasmPromise<Value>): Value;
    <Value>(this: void, value: Value): Value;
  };
  /** Prints a message. */
  Trace: (this: void, message: string) => void;
  /** Starts a thread, as `CreateThread` does, and returns whether it could. */
  CreateThreadNow: (this: void, handler: (this: void) => void) => boolean;
}

interface AmericasmJson {
  /** Encodes a value. `indent` pretty-prints with two spaces. Raises an error for functions. */
  encode(this: void, value: any, options?: { indent?: boolean }): string;
  /** Decodes a text. Invalid text gives nil, or raises an error when `isStrict` is true. */
  decode(this: void, text: string, isStrict?: boolean): any;
}

declare const json: AmericasmJson;

/** Every way to read two to four of the given components at once, such as `xy` or `zyx`. */
type AmericasmSwizzles<Component extends string> = Readonly<
  Record<`${Component}${Component}`, AmericasmVector2> &
    Record<`${Component}${Component}${Component}`, AmericasmVector3> &
    Record<`${Component}${Component}${Component}${Component}`, AmericasmVector4>
>;

/**
 * The operators of a vector: `a.add(b)` becomes `a + b` in Lua. Vectors of different sizes give a
 * vector of the smaller size. Compare with `===`, and turn into text with a template string.
 */
interface AmericasmVectorOperators<Vector> {
  add: LuaAdditionMethod<Vector | number, Vector>;
  subtract: LuaSubtractionMethod<Vector | number, Vector>;
  multiply: LuaMultiplicationMethod<Vector | number, Vector>;
  divide: LuaDivisionMethod<Vector | number, Vector>;
  negate: LuaNegationMethod<Vector>;
  /** The distance from the origin: `#vector` in Lua. */
  length: LuaLengthMethod<number>;
  /** A component by its position, from 1. */
  [position: number]: number;
}

// The type `vector3` is any table with `x`, `y` and `z`. The types below also have the operators,
// which only the vectors of compat support.

interface AmericasmVector2
  extends AmericasmVectorOperators<AmericasmVector2>, AmericasmSwizzles<'x' | 'y'> {
  x: number;
  y: number;
}

interface AmericasmVector3
  extends AmericasmVectorOperators<AmericasmVector3>, AmericasmSwizzles<'x' | 'y' | 'z'> {
  x: number;
  y: number;
  z: number;
}

interface AmericasmVector4
  extends AmericasmVectorOperators<AmericasmVector4>, AmericasmSwizzles<'x' | 'y' | 'z' | 'w'> {
  x: number;
  y: number;
  z: number;
  w: number;
}

/** Components by name or in order. Missing ones are 0. */
type AmericasmVectorSource = { x?: number; y?: number; z?: number; w?: number } | number[];

/** Creates a vector. Missing components are 0, but a single number fills all of them. */
declare function vector2(this: void, x?: number, y?: number): AmericasmVector2;
declare function vector2(this: void, source: AmericasmVectorSource): AmericasmVector2;

/** Creates a vector. Missing components are 0, but a single number fills all of them. */
declare function vector3(this: void, x?: number, y?: number, z?: number): AmericasmVector3;
declare function vector3(this: void, source: AmericasmVectorSource): AmericasmVector3;

/** Creates a vector. Missing components are 0, but a single number fills all of them. */
declare function vector4(
  this: void,
  x?: number,
  y?: number,
  z?: number,
  w?: number
): AmericasmVector4;
declare function vector4(this: void, source: AmericasmVectorSource): AmericasmVector4;

/** The same as `vector2`. */
declare const vec2: typeof vector2;

/** The same as `vector3`. */
declare const vec3: typeof vector3;

/** The same as `vector4`. */
declare const vec4: typeof vector4;

/** Creates the vector that matches the number of arguments. */
declare function vec(this: void, x?: number, y?: number): AmericasmVector2;
declare function vec(this: void, source: AmericasmVectorSource): AmericasmVector2;
declare function vec(this: void, x: number, y: number, z: number): AmericasmVector3;
declare function vec(this: void, x: number, y: number, z: number, w: number): AmericasmVector4;

/** Scales a vector to length 1. A zero vector stays as it is. */
declare function norm<Vector extends AmericasmVector2 | AmericasmVector3 | AmericasmVector4>(
  this: void,
  vector: Vector
): Vector;

/** A promise of compat. It is not a JavaScript promise: wait for it with `Citizen.Await`. */
interface AmericasmPromise<Value = any> {
  readonly state: 'pending' | 'fulfilled' | 'rejected';
  /** The value, or the reason of a rejection. Nil while pending. */
  readonly value: Value | undefined;
  resolve(value?: Value | AmericasmPromise<Value>): void;
  reject(reason?: any): void;
  /** Runs a callback once the promise settles and returns a promise for the callback's result. */
  next<Fulfilled = Value, Rejected = never>(
    onFulfilled?: (this: void, value: Value) => Fulfilled | AmericasmPromise<Fulfilled>,
    onRejected?: (this: void, reason: any) => Rejected | AmericasmPromise<Rejected>
  ): AmericasmPromise<Fulfilled | Rejected>;
}

interface AmericasmPromiseLibrary {
  /** Creates a promise. Settle it in the executor, or later with `resolve` and `reject`. */
  new: <Value = any>(
    this: void,
    executor?: (
      this: void,
      resolve: (this: void, value?: Value | AmericasmPromise<Value>) => void,
      reject: (this: void, reason?: any) => void
    ) => void
  ) => AmericasmPromise<Value>;
  /** Resolves with every value once all are resolved, or rejects with the first rejection. */
  all<Value>(
    this: void,
    list: readonly (Value | AmericasmPromise<Value>)[]
  ): AmericasmPromise<Value[]>;
  all<Values extends readonly unknown[] | []>(
    this: void,
    list: Values
  ): AmericasmPromise<{
    -readonly [Index in keyof Values]: Values[Index] extends AmericasmPromise<infer Value>
      ? Value
      : Values[Index];
  }>;
}

declare const promise: AmericasmPromiseLibrary;

/** Whether the script runs on the server. */
declare function IsDuplicityVersion(this: void): boolean;

/** The hash of a name as a signed 32-bit integer. Upper and lower case give the same hash. */
declare function GetHashKey(this: void, name: string): number;

/** The same as `GetHashKey`. */
declare const joaat: typeof GetHashKey;

/** Registers a net event, as `RegisterNetEvent` does, and returns whether it could. */
declare function RegisterServerEvent(
  this: void,
  eventName: string,
  handler?: (this: void, ...args: any[]) => void
): boolean;

/** The player id in a state bag name such as `player:12`, or 0. */
declare function GetPlayerFromStateBagName(this: void, bagName: string): number;

/** The network id in a state bag name such as `entity:40`, or 0. */
declare function GetEntityFromStateBagName(this: void, bagName: string): number;

/** Reads a convar as a boolean. */
declare function GetConvarBool(this: void, name: string, defaultValue?: boolean): boolean;

/** The name of the game: `gta6`. */
declare function GetGameName(this: void): string;
