/**
 * Globals for AmericasM server resources that run in Node.js (`runtime = "node"`).
 * See docs/NODE.md. Copy this file into a resource and include it in tsconfig.json.
 */

interface AmericasmNodeStateBag {
  [key: string]: any;
  set(key: string, value: any, replicated?: boolean): void;
}

type AmericasmHandler = (...args: any[]) => void | Promise<void>;

/** The player who sent the current net event or command (`""` for server events). */
declare var source: any;

declare function on(name: string, handler: AmericasmHandler): AmericasmHandler;
declare function AddEventHandler(name: string, handler: AmericasmHandler): AmericasmHandler;
declare function addEventListener(name: string, handler: AmericasmHandler): AmericasmHandler;
/** Lets clients send `name`; with a handler, also listens for it. */
declare function onNet(name: string, handler?: AmericasmHandler): AmericasmHandler | undefined;
declare function RegisterNetEvent(name: string, handler?: AmericasmHandler): AmericasmHandler | undefined;
declare function addNetEventListener(name: string, handler?: AmericasmHandler): AmericasmHandler | undefined;
declare function off(name: string, handler: AmericasmHandler): void;
declare function RemoveEventHandler(name: string, handler: AmericasmHandler): void;
declare function removeEventListener(name: string, handler: AmericasmHandler): void;
/** Sends an event to server resources (all runtimes). */
declare function emit(name: string, ...args: any[]): void;
declare function TriggerEvent(name: string, ...args: any[]): void;
/** Sends an event to one player, or to everyone with `-1`. */
declare function emitNet(name: string, target: number | string, ...args: any[]): void;
declare function TriggerClientEvent(name: string, target: number | string, ...args: any[]): void;
declare function CancelEvent(): void;
declare function WasEventCanceled(): boolean;

/**
 * `exports('name', fn)` exports `fn` from this resource; `exports.other.name(...)` calls an
 * export of another resource. Typed `any` because @types/node declares the same global.
 */
declare var exports: any;

declare function RegisterCommand(
  name: string,
  handler: (source: number, args: string[], raw: string) => void | Promise<void>,
  restricted: boolean,
): void;

declare function GetPlayers(): string[];
declare function GetNumPlayerIndices(): number;
declare function GetPlayerFromIndex(index: number): string | null;
declare function GetPlayerIdentifiers(player: number | string): string[];
declare function GetNumPlayerIdentifiers(player: number | string): number;
declare function GetPlayerIdentifier(player: number | string, index: number): string | null;
declare function DropPlayer(player: number | string, reason: string): void;

declare const GlobalState: AmericasmNodeStateBag;
declare function Player(id: number | string): { id: number; state: AmericasmNodeStateBag };
declare function Entity(id: number): { id: number; state: AmericasmNodeStateBag };

declare function GetConvar(name: string, fallback?: string): string;
declare function GetConvarInt(name: string, fallback?: number): number;
declare function SetConvar(name: string, value: string | number | boolean): void;
declare function SetConvarReplicated(name: string, value: string | number | boolean): void;

declare function GetCurrentResourceName(): string;
declare function GetInvokingResource(): string | null;
declare function GetResourcePath(name?: string): string | null;
declare function GetResourceState(name: string): 'started' | 'missing';
declare function LoadResourceFile(resource: string, file: string): string | null;

/** Runs `fn` every server tick; returns an id for clearTick. */
declare function setTick(fn: () => void | Promise<void>): number;
declare function clearTick(id: number): void;
declare function Wait(ms: number): Promise<void>;
declare function Delay(ms: number): Promise<void>;
declare function GetGameTimer(): number;
declare function IsDuplicityVersion(): boolean;
declare function print(...args: any[]): void;
