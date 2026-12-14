using System.Numerics;
using System.Reflection;
using System.Runtime.Loader;
using AmericasM;

public class Fixture : BaseScript
{
    int ticks;

    public Fixture()
    {
        // Sent by a player: a net event, which only reaches handlers once registered.
        RegisterNetEvent("cs:hello");
        EventHandlers["cs:hello"] += new Action<string, int>((who, n) =>
            Debug.WriteLine($"hi {who} {n + 1} from {Source}"));
        EventHandlers["cs:vec"] += new Action<Vector3>(v =>
            Debug.WriteLine($"vec {v.X} {v.Y} {v.Z} {API.GetCurrentResourceName()}"));
        EventHandlers["cs:fn"] += new Action(() =>
            Debug.WriteLine($"lua says {Natives.Call<LuaFunction>("MakeTimes", 21)!.Invoke<int>(2)}"));
        EventHandlers["cs:empty"] += new Action(() =>
            Debug.WriteLine($"empty {Natives.Call<List<object>>("Empty")!.Count} {Natives.Call<Dictionary<string, object>>("Empty")!.Count}"));
        EventHandlers["cs:exports"] += new Action(() =>
        {
            dynamic bank = Exports["bank"];
            var all = Exports["bank"].Invoke("balance", 5);
            Debug.WriteLine($"bank {(int)bank.balance(4)} {all[0]}");
        });
        Exports.Add("twice", new Func<int, int>(x => x * 2));
        Exports.Add("tickCount", new Func<int>(() => ticks));
        Exports.Add("delegateCount", new Func<int>(() =>
        {
            var resType = typeof(BaseScript).Assembly.GetType("AmericasM.Resource")!;
            var current = resType.GetProperty("Current", BindingFlags.Public | BindingFlags.Static)!.GetValue(null)!;
            return (int)resType.GetProperty("DelegateCount", BindingFlags.NonPublic | BindingFlags.Instance)!.GetValue(current)!;
        }));
        Exports.Add("tryLoadUnsafeName", new Func<string, string>(badName =>
        {
            var alc = AssemblyLoadContext.GetLoadContext(typeof(Fixture).Assembly)!;
            try
            {
                alc.LoadFromAssemblyName(new AssemblyName(badName));
                return "allowed";
            }
            catch (Exception e)
            {
                return e.GetType().Name + ": " + e.Message;
            }
        }));
        EventHandlers["cs:throw"] += new Action(() => throw new InvalidOperationException("boom"));
        EventHandlers["cs:varargs"] += new Action(() =>
        {
            ServerNatives.TriggerEvent("cs:varargs_zero");
            ServerNatives.TriggerEvent("cs:varargs_two", 1, "a");
            ServerNatives.TriggerClientEvent("cs:client_zero", -1);
            ServerNatives.TriggerClientEvent("cs:client_two", 7, 42, "ok");
        });
        RegisterCommand("cscmd", (src, args, raw) =>
            Debug.WriteLine($"cmd {src} {args.Count} {raw}"));
        Debug.WriteLine(FixtureLib.Greeting.Of("cs"));
        Tick += OnTick;
    }

    async Task OnTick()
    {
        ticks++;
        if (ticks == 1)
        {
            await Delay(0);
            Debug.WriteLine("after delay");
            TriggerEvent("cs:ticked", ticks, new Vector3(1, 2, 3));
        }
    }
}
