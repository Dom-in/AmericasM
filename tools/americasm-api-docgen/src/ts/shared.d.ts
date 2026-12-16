/**
 * The server id of the player behind the event that is being handled, or 0 when there is none.
 */
declare const source: number;

/** Prints its arguments to the server console, or to the F8 console on a client. */
declare function print(this: void, ...args: any[]): void;

/** `console.log` and the others print, as `print` does. */
interface Console {
  log(...data: any[]): void;
  info(...data: any[]): void;
  warn(...data: any[]): void;
  error(...data: any[]): void;
  trace(...data: any[]): void;
  assert(condition?: boolean, ...data: any[]): void;
}

declare var console: Console;

/** A position or direction. */
interface vector3 {
  x: number;
  y: number;
  z: number;
}

interface AmericasmStateBag {
  [key: string]: any;
}

/** The state bag that every side shares. Assigning a key replicates it. */
declare const GlobalState: AmericasmStateBag;

/**
 * The exports of other resources, by resource name. Extend it to type a resource's exports:
 *
 * ```ts
 * interface AmericasmExports {
 *   bank: { balance(player: number): number };
 * }
 * ```
 */
interface AmericasmExports {
  /** Registers an export of this resource. */
  (this: void, name: string, handler: (this: void, ...args: any[]) => any): void;
  [resourceName: string]: any;
}

declare const exports: AmericasmExports;

interface AmericasmCitizen {
  CreateThread: typeof CreateThread;
  SetTimeout: typeof SetTimeout;
  Wait: typeof Wait;
}

/** The scheduling functions, grouped. */
declare const Citizen: AmericasmCitizen;

/** A clothing or barber shop zone. */
interface AmericasmShopZone {
  id: string;
  name: string;
  kind: string;
  x: number;
  y: number;
  z: number;
  radius: number;
}

/** A notification. */
interface AmericasmNotice {
  title?: string;
  description?: string;
  /** Used when `description` is missing. */
  text?: string;
  /** Used when `description` and `text` are missing. */
  message?: string;
  type?: 'info' | 'inform' | 'success' | 'warning' | 'error';
  /** Milliseconds, 1000 to 30000. */
  duration?: number;
}

/**
 * The events AmericasM raises itself, with their handlers. Each side adds its own.
 * Extend it to type the events of your resource.
 */
interface AmericasmBuiltinEvents {
  /** A resource started, this one included. */
  onResourceStart: (this: void, resourceName: string) => void;
  /** A resource is stopping. Clean up here. */
  onResourceStop: (this: void, resourceName: string) => void;
}

/** The handler of a built-in event, or any handler for another event name. */
type AmericasmEventHandler<Name extends string> = Name extends keyof AmericasmBuiltinEvents
  ? AmericasmBuiltinEvents[Name]
  : (this: void, ...args: any[]) => void;

declare function AddEventHandler<Name extends keyof AmericasmBuiltinEvents | (string & {})>(
  this: void,
  eventName: Name,
  handler: AmericasmEventHandler<Name>
): void;

declare function GetShopZones(this: void): AmericasmShopZone[];
