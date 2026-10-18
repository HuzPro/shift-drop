// Real mouse/keyboard input for VM tests. Compile in the VM:
//   Add-Type -Path Drive.cs -OutputAssembly C:\stuntvm\inbox\drive.exe -OutputType WindowsApplication
// Steps (run in order), e.g.:
//   drive.exe move 640 440  down  glide 1680 560  wait 250  tap shift  wait 3000  glide 1585 590  wait 3000  up
//   drive.exe click 900 500   rclick 900 500   key esc   text "hello"
using System;
using System.Runtime.InteropServices;
using System.Threading;

public static class Drive
{
    [StructLayout(LayoutKind.Sequential)] struct MI { public int dx, dy; public uint data, flags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Sequential)] struct KI { public ushort vk, scan; public uint flags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Explicit)] struct U { [FieldOffset(0)] public MI mi; [FieldOffset(0)] public KI ki; }
    [StructLayout(LayoutKind.Sequential)] struct IN { public uint type; public U u; }
    [DllImport("user32.dll")] static extern uint SendInput(uint n, IN[] i, int size);
    [DllImport("user32.dll")] static extern int GetSystemMetrics(int i);
    [DllImport("user32.dll")] static extern bool GetCursorPos(out POINT p);
    struct POINT { public int X, Y; }

    static void S(IN i) { SendInput(1, new[] { i }, Marshal.SizeOf(typeof(IN))); }
    static void Move(int x, int y)
    {
        int w = GetSystemMetrics(0), h = GetSystemMetrics(1);
        S(new IN { type = 0, u = new U { mi = new MI { dx = x * 65535 / (w - 1), dy = y * 65535 / (h - 1), flags = 0x8001 } } });
    }
    static void Mouse(uint flags) { S(new IN { type = 0, u = new U { mi = new MI { flags = flags } } }); }
    static void Key(ushort vk, bool up) { S(new IN { type = 1, u = new U { ki = new KI { vk = vk, flags = up ? 2u : 0u } } }); }
    static ushort Vk(string k)
    {
        switch (k.ToLowerInvariant())
        {
            case "shift": return 0xA0; case "ctrl": return 0xA2; case "alt": return 0xA4; case "esc": return 0x1B;
            case "enter": return 0x0D; case "space": return 0x20; case "tab": return 0x09; case "win": return 0x5B;
            case "left": return 0x25; case "up": return 0x26; case "right": return 0x27; case "down": return 0x28;
            case "delete": return 0x2E; case "backspace": return 0x08;
            default: return (ushort)char.ToUpperInvariant(k[0]);
        }
    }

    public static void Main(string[] a)
    {
        for (int i = 0; i < a.Length; i++)
        {
            switch (a[i])
            {
                case "move": Move(int.Parse(a[++i]), int.Parse(a[++i])); Thread.Sleep(60); break;
                case "down": Mouse(2); Thread.Sleep(80); break;
                case "up": Mouse(4); Thread.Sleep(80); break;
                case "rdown": Mouse(8); Thread.Sleep(80); break;
                case "rup": Mouse(16); Thread.Sleep(80); break;
                case "click": Move(int.Parse(a[++i]), int.Parse(a[++i])); Thread.Sleep(60); Mouse(2); Mouse(4); Thread.Sleep(120); break;
                case "rclick": Move(int.Parse(a[++i]), int.Parse(a[++i])); Thread.Sleep(60); Mouse(8); Mouse(16); Thread.Sleep(120); break;
                case "glide":
                {
                    int x1 = int.Parse(a[++i]), y1 = int.Parse(a[++i]);
                    POINT p; GetCursorPos(out p);
                    for (int s = 1; s <= 24; s++) { Move(p.X + (x1 - p.X) * s / 24, p.Y + (y1 - p.Y) * s / 24); Thread.Sleep(16); }
                    break;
                }
                case "wait": Thread.Sleep(int.Parse(a[++i])); break;
                case "tap": { ushort v = Vk(a[++i]); Key(v, false); Thread.Sleep(50); Key(v, true); Thread.Sleep(50); break; }
                case "press": Key(Vk(a[++i]), false); break;
                case "release": Key(Vk(a[++i]), true); break;
                case "key": { ushort v = Vk(a[++i]); Key(v, false); Key(v, true); Thread.Sleep(60); break; }
                case "text":
                    foreach (char c in a[++i])
                    {
                        S(new IN { type = 1, u = new U { ki = new KI { scan = c, flags = 4 } } });
                        S(new IN { type = 1, u = new U { ki = new KI { scan = c, flags = 6 } } });
                    }
                    break;
            }
        }
    }
}
