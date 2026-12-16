/** A weapon or handheld item the local player can draw. */
interface AmericasmOwnedWeapon {
  hash: number;
  /** For example `pistol`, `rifle` or `gadget`. */
  group: string;
  /** Names gadgets. */
  label: string;
  held: boolean;
}

/** A full-screen effect the game is running. */
interface AmericasmScreenEffect {
  hash: number;
  /** The part of the game that plays the effect. */
  group: number;
  /** 0 to 1. */
  strength: number;
  stopping: boolean;
}

interface AmericasmWorldMarkerOptions {
  x: number;
  y: number;
  z: number;
  /** 0 to 255, 0 by default. */
  kind?: number;
  /** 1 on each axis by default. */
  scale?: vector3 | [x: number, y: number, z: number];
  color?:
    { r: number; g: number; b: number; a?: number } | [r: number, g: number, b: number, a?: number];
  /** Metres, 40 by default. */
  drawDist?: number;
}

interface AmericasmEmoteProp {
  /** Prop model hash or name. */
  model: number | string;
}

/** Clothing and barber slots, as drawable and texture numbers. */
interface AmericasmShopAppearance {
  hair_style?: number;
  hair_color?: number;
  beard_style?: number;
  top_drawable?: number;
  top_texture?: number;
  pants_drawable?: number;
  pants_texture?: number;
  shoes_drawable?: number;
  shoes_texture?: number;
  accessories_drawable?: number;
  accessories_texture?: number;
  hat?: number;
  glasses?: number;
  undershirt?: number;
  /** A game character's outfit hash. */
  outfit?: number;
}

interface AmericasmSettingsSection {
  title?: string;
  rows: AmericasmSettingsRow[];
}

type AmericasmSettingsRow = {
  /** 1 to 32 of `A-Z a-z 0-9 _ -`, unique in the tab. */
  id: string;
  label?: string;
  description?: string;
} & (
  | { type: 'switch'; value?: boolean; off?: string; on?: string }
  /** `value` is an option's number, from 1, or its text. */
  | { type: 'list'; options: string[]; value?: number | string }
  /** From `min` (0 by default) to `max` (1000 at most). */
  | { type: 'slider'; min?: number; max: number; value?: number }
  | { type: 'button' }
);

/** An out-argument for `InvokeNative`: the native's value comes back after its result. */
interface AmericasmPointerValue {
  readonly __americasm_native_pointer: 'int' | 'float' | 'vector';
}

/** An entity that a native returned. Pass it to other natives only. */
interface AmericasmEntityHandle {
  readonly __americasm_native_handle: true;
  readonly [position: number]: number;
}

type AmericasmNativeArgument =
  number | string | boolean | vector3 | AmericasmPointerValue | AmericasmEntityHandle | undefined;

// The stubs only name these two in the description of `PointerValueInt`, so they are handwritten.

/** An out-argument that returns a float. See `PointerValueInt`. */
declare function PointerValueFloat(this: void): AmericasmPointerValue;

/** An out-argument that returns a vector. See `PointerValueInt`. */
declare function PointerValueVector(this: void): AmericasmPointerValue;

interface AmericasmBuiltinEvents {
  /** A resource started on this client. */
  onClientResourceStart: (this: void, resourceName: string) => void;
  /** A resource stopped on this client. */
  onClientResourceStop: (this: void, resourceName: string) => void;
  /** Photo mode started or stopped, for example to hide your own HUD. */
  'americasm:photoMode': (this: void, isActive: boolean) => void;
  /**
   * The player changed a row in one of this resource's settings tabs. `value` is a switch's
   * boolean, a list's option number (from 1), a slider's number, or `true` for a button.
   */
  'americasm:settingChanged': (
    this: void,
    tab: string,
    row: string,
    value: boolean | number
  ) => void;
}

declare function GetScreenEffects(this: void): AmericasmScreenEffect[] | undefined;

declare function GetCurrentShopZone(this: void): AmericasmShopZone | undefined;

declare function Notify(this: void, notice: string | AmericasmNotice): void;

declare function RegisterNUICallback(
  this: void,
  name: string,
  handler: (this: void, data: any, cb: (this: void, reply: any) => void) => void
): boolean;

declare function RegisterWorldMarker(this: void, opts: AmericasmWorldMarkerOptions): number;

declare function PlayEmote(
  this: void,
  dictHashOrName: number | string,
  clipHashOrName: number | string,
  flags?: number,
  propSpec?: number | string | AmericasmEmoteProp
): boolean;

declare function GetOwnedWeapons(this: void): AmericasmOwnedWeapon[];

declare function SubmitShopAppearance(
  this: void,
  shopId: string,
  kind: 'clothing' | 'barber' | 0 | 1,
  patchTable: AmericasmShopAppearance
): boolean;

declare function IsControlJustPressed(this: void, group: number, control: number): boolean;
declare function IsControlJustPressed(this: void, keyName: string): boolean;

declare function AddSettingsTab(
  this: void,
  id: string,
  label: string,
  sections: AmericasmSettingsSection[]
): void;

declare function World3dToScreen2d(
  this: void,
  x: number,
  y: number,
  z: number
): LuaMultiReturn<[isVisible: boolean, x: number, y: number]>;
declare function World3dToScreen2d(
  this: void,
  position: vector3
): LuaMultiReturn<[isVisible: boolean, x: number, y: number]>;

declare function SetDrawOrigin(this: void, x: number, y: number, z: number): void;
declare function SetDrawOrigin(this: void, position: vector3): void;

declare function InvokeNative(
  this: void,
  hash: number | string,
  ...args: AmericasmNativeArgument[]
): LuaMultiReturn<[number, ...any[]]>;

declare function InvokeNativeFloat(
  this: void,
  hash: number | string,
  ...args: AmericasmNativeArgument[]
): LuaMultiReturn<[number, ...any[]]>;

declare function InvokeNativeBool(
  this: void,
  hash: number | string,
  ...args: AmericasmNativeArgument[]
): LuaMultiReturn<[boolean, ...any[]]>;

declare function InvokeNativeVector(
  this: void,
  hash: number | string,
  ...args: AmericasmNativeArgument[]
): LuaMultiReturn<[vector3, ...any[]]>;

declare function InvokeNativeString(
  this: void,
  hash: number | string,
  ...args: AmericasmNativeArgument[]
): LuaMultiReturn<[string | undefined, ...any[]]>;

declare function PointerValueInt(this: void): AmericasmPointerValue;
