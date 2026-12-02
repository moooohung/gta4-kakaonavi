using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Drawing;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows.Forms;

public static class PqpLaunch
{
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct Startup
    {
        public int size;
        public string reserved, desktop, title;
        public int x, y, width, height, charsX, charsY, fill, flags;
        public short show, reservedSize;
        public IntPtr reservedBytes, stdin, stdout, stderr;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct Child
    {
        public IntPtr process, thread;
        public uint pid, tid;
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr mode, uint flags, uint access, IntPtr attributes);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr OpenDesktopW(string name, uint flags, bool inherit, uint access);
    [DllImport("user32.dll")] static extern bool CloseDesktop(IntPtr desktop);
    [DllImport("user32.dll")] static extern IntPtr GetThreadDesktop(uint thread);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool GetUserObjectInformationW(IntPtr handle, int index, StringBuilder name, int length, out int needed);
    [DllImport("user32.dll", SetLastError = true)] static extern bool SetThreadDesktop(IntPtr desktop);
    [DllImport("user32.dll")] static extern bool SwitchDesktop(IntPtr desktop);
    [DllImport("user32.dll", SetLastError = true)]
    static extern bool RegisterHotKey(IntPtr window, int id, uint modifiers, uint key);
    [DllImport("user32.dll")] static extern bool UnregisterHotKey(IntPtr window, int id);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcessW(string app, StringBuilder cmd, IntPtr pa, IntPtr ta, bool inherit,
        uint flags, IntPtr env, string dir, ref Startup startup, out Child child);
    [DllImport("kernel32.dll")] static extern uint WaitForSingleObject(IntPtr handle, uint ms);
    [DllImport("kernel32.dll")] static extern bool GetExitCodeProcess(IntPtr process, out uint code);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);

    const uint GenericAll = 0x10000000;
    const uint NoConsole = 0x08000000;
    const int ReturnKey = 1;
    const uint CtrlAltNoRepeat = 0x4003, F9 = 0x78;

    static Child Start(string command, string desktop, bool inherit)
    {
        var startup = new Startup { size = Marshal.SizeOf<Startup>(), desktop = desktop };
        if (!CreateProcessW(null, new StringBuilder(command), IntPtr.Zero, IntPtr.Zero, inherit, NoConsole,
            IntPtr.Zero, null, ref startup, out var child))
            throw new Win32Exception();
        CloseHandle(child.thread);
        return child;
    }

    public static int Run(string command, string desktop, string statusCommand)
    {
        var desk = desktop.Length == 0 ? IntPtr.Zero :
            CreateDesktopW(desktop, IntPtr.Zero, IntPtr.Zero, 0, GenericAll, IntPtr.Zero);
        if (desktop.Length != 0 && desk == IntPtr.Zero) throw new Win32Exception();
        try
        {
            var supervisor = Start(command, desk == IntPtr.Zero ? null : @"WinSta0\" + desktop, true);
            try
            {
                if (statusCommand.Length != 0)
                {
                    Environment.SetEnvironmentVariable("PQPNAVI_SUPERVISOR_PID", supervisor.pid.ToString(CultureInfo.InvariantCulture));
                    try { CloseHandle(Start(statusCommand, null, false).process); }
                    catch (Win32Exception error) { Console.Error.WriteLine(error.Message); }
                }
                WaitForSingleObject(supervisor.process, uint.MaxValue);
                return GetExitCodeProcess(supervisor.process, out var code) ? (int)code : 1;
            }
            finally { CloseHandle(supervisor.process); }
        }
        finally { if (desk != IntPtr.Zero) CloseDesktop(desk); }
    }

    public static void Status()
    {
        Application.SetHighDpiMode(HighDpiMode.PerMonitorV2);
        var supervisorPid = int.Parse(Environment.GetEnvironmentVariable("PQPNAVI_SUPERVISOR_PID"), CultureInfo.InvariantCulture);
        var desktop = Environment.GetEnvironmentVariable("GAME_DESKTOP");
        var log = Path.Combine(Environment.GetEnvironmentVariable("HOST_DIR"), "PqpNavi.log");
        var engine = Environment.GetEnvironmentVariable("ENGINE");
        engine = char.ToUpperInvariant(engine[0]) + engine.Substring(1);
        var course = Environment.GetEnvironmentVariable("PQPNAVI_TEST_COURSE");
        if (string.IsNullOrWhiteSpace(course))
        {
            course = "–";
            var ini = Path.Combine(Environment.GetEnvironmentVariable("TEST_SOURCE"), "PqpNavi.test.ini");
            foreach (var line in File.ReadLines(ini))
                if (Regex.IsMatch(line, @"^\s*waypoint\s*=")) { course = "지정 경로"; break; }
        }
        using var supervisor = Process.GetProcessById(supervisorPid);
        if (supervisor.HasExited) return;
        const int NameInfo = 2;
        var name = new StringBuilder(256);
        if (!GetUserObjectInformationW(GetThreadDesktop(GetCurrentThreadId()), NameInfo, name, name.Capacity * 2, out _))
            throw new Win32Exception();
        var home = OpenDesktopW(name.ToString(), 0, false, GenericAll);
        if (home == IntPtr.Zero) throw new Win32Exception();
        var test = OpenDesktopW(desktop, 0, false, GenericAll);
        if (test == IntPtr.Zero)
        {
            var error = new Win32Exception();
            CloseDesktop(home);
            throw error;
        }
        try { new Viewer(supervisor, home, test, log, engine, course).Run(); }
        finally
        {
            CloseDesktop(test);
            CloseDesktop(home);
        }
    }

    sealed class Viewer
    {
        readonly Process supervisor;
        readonly IntPtr home, test;
        readonly string log, heading;
        readonly DateTime started;
        readonly Progress progress = new Progress();
        readonly object gate = new object();
        bool ready, watching, ended;
        NonactivatingForm back;

        public Viewer(Process supervisor, IntPtr home, IntPtr test, string log, string engine, string course)
        {
            this.supervisor = supervisor;
            this.home = home;
            this.test = test;
            this.log = log;
            started = supervisor.StartTime.ToUniversalTime();
            heading = $"엔진  {engine}\r\n코스  {course}";
        }

        public void Run()
        {
            Application.EnableVisualStyles();
            var worker = new Thread(ReturnWindow) { IsBackground = true };
            worker.SetApartmentState(ApartmentState.STA);
            worker.Start();
            using var form = new NonactivatingForm(true, "PqpNavi 시험", new Size(305, 216));
            var details = new Label { Bounds = form.Scaled(new Rectangle(16, 14, 273, 154)) };
            form.Controls.Add(details);
            var watch = form.Action("게임 보기", form.Scaled(new Rectangle(16, 168, 116, 32)), () =>
            {
                lock (gate)
                    if (ready && !ended && !supervisor.HasExited && SwitchDesktop(test)) watching = true;
            });
            using var timer = new System.Windows.Forms.Timer { Interval = 250 };
            StreamReader reader = null;
            string tail = "";
            void Update(object sender, EventArgs args)
            {
                if (reader == null && File.Exists(log) && File.GetLastWriteTimeUtc(log) >= started)
                {
                    try
                    {
                        reader = new StreamReader(new FileStream(log, FileMode.Open, FileAccess.Read,
                            FileShare.ReadWrite | FileShare.Delete));
                    }
                    catch (FileNotFoundException) { }
                }
                if (reader != null)
                {
                    var lines = (tail + reader.ReadToEnd()).Split('\n');
                    for (var i = 0; i < lines.Length - 1; i++) progress.Read(lines[i].TrimEnd('\r'));
                    tail = lines[lines.Length - 1];
                }
                details.Text = heading + "\r\n" + progress.Display(DateTime.UtcNow - started);
                lock (gate)
                {
                    watch.Enabled = ready;
                    if (supervisor.HasExited) ended = true;
                    if (ended) form.Close();
                }
            }
            timer.Tick += Update;
            Update(null, EventArgs.Empty);
            try
            {
                if (!ended)
                {
                    timer.Start();
                    Application.Run(form);
                }
            }
            finally
            {
                reader?.Dispose();
                lock (gate)
                {
                    ended = true;
                    if (back != null && !watching) back.BeginInvoke((Action)back.Close);
                }
                worker.Join();
            }
        }

        void ReturnWindow()
        {
            if (!SetThreadDesktop(test)) { Console.Error.WriteLine(new Win32Exception().Message); return; }
            using var form = new NonactivatingForm(false, "PqpNavi 시험", new Size(218, 34));
            form.StartPosition = FormStartPosition.Manual;
            var margin = form.Scaled(new Rectangle(24, 24, 0, 0)).Location;
            form.Location = new Point(Screen.PrimaryScreen.Bounds.Left + margin.X, Screen.PrimaryScreen.Bounds.Top + margin.Y);
            form.TopMost = true;
            var window = form.Handle;
            if (!RegisterHotKey(window, ReturnKey, CtrlAltNoRepeat, F9))
            {
                Console.Error.WriteLine(new Win32Exception().Message);
                return;
            }
            try
            {
                void Return()
                {
                    lock (gate)
                        if (watching && SwitchDesktop(home))
                        {
                            watching = false;
                            if (ended)
                            {
                                back = null;
                                form.Close();
                            }
                        }
                }
                form.OnHotkey = Return;
                form.Action("돌아가기 (Ctrl+Alt+F9)", form.ClientRectangle, Return);
                lock (gate)
                {
                    if (ended) return;
                    back = form;
                    ready = true;
                }
                Application.Run(form);
            }
            finally { UnregisterHotKey(window, ReturnKey); }
        }
    }

    static class Identity
    {
        [ComImport, Guid("886D8EEB-8CF2-4446-8D02-CDBA1DBDCF99"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        interface IPropertyStore
        {
            void GetCount(out uint count);
            void GetAt(uint index, out Key key);
            void GetValue(ref Key key, out Value value);
            void SetValue(ref Key key, ref Value value);
            void Commit();
        }

        [StructLayout(LayoutKind.Sequential, Pack = 4)]
        struct Key
        {
            public Guid format;
            public uint id;
        }

        [StructLayout(LayoutKind.Explicit, Size = 24)]
        struct Value
        {
            [FieldOffset(0)] public ushort type;
            [FieldOffset(8)] public IntPtr text;
            [FieldOffset(8)] public short flag;
        }

        [DllImport("shell32.dll", PreserveSig = false)]
        [return: MarshalAs(UnmanagedType.Interface)]
        static extern IPropertyStore SHGetPropertyStoreForWindow(IntPtr window, ref Guid iid);

        static readonly Guid AppUserModel = new Guid("9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3");
        const uint Id = 5, DisplayName = 4, PreventPinning = 9;
        const ushort Empty = 0, Bool = 11, Text = 31;

        // A null id takes the identity off again, as a window must before it is destroyed.
        public static void Set(IntPtr window, string id, string name)
        {
            var iid = typeof(IPropertyStore).GUID;
            var store = SHGetPropertyStoreForWindow(window, ref iid);
            try
            {
                Put(store, DisplayName, id == null ? new Value() : new Value { type = Text, text = Marshal.StringToCoTaskMemUni(name) });
                Put(store, PreventPinning, id == null ? new Value() : new Value { type = Bool, flag = -1 });
                Put(store, Id, id == null ? new Value() : new Value { type = Text, text = Marshal.StringToCoTaskMemUni(id) });
                store.Commit();
            }
            finally { Marshal.ReleaseComObject(store); }
        }

        static void Put(IPropertyStore store, uint id, Value value)
        {
            var key = new Key { format = AppUserModel, id = id };
            try { store.SetValue(ref key, ref value); }
            finally { if (value.type == Text) Marshal.FreeCoTaskMem(value.text); }
        }
    }

    sealed class NonactivatingForm : Form
    {
        readonly bool taskbar;
        public Action OnHotkey;
        public NonactivatingForm(bool taskbar, string title, Size size)
        {
            this.taskbar = taskbar;
            Text = title;
            AutoScaleMode = AutoScaleMode.None;
            ClientSize = Scaled(new Rectangle(Point.Empty, size)).Size;
            ShowInTaskbar = taskbar;
            FormBorderStyle = taskbar ? FormBorderStyle.FixedSingle : FormBorderStyle.None;
            ControlBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            BackColor = SystemColors.Window;
            Font = SystemFonts.MessageBoxFont;
        }
        public Rectangle Scaled(Rectangle r)
        {
            int At(int v) => v * DeviceDpi / 96;
            return new Rectangle(At(r.X), At(r.Y), At(r.Width), At(r.Height));
        }
        // The taskbar names a window's button after its process, pwsh, unless the window carries an app identity of
        // its own with a display name.
        protected override void OnHandleCreated(EventArgs e)
        {
            base.OnHandleCreated(e);
            if (taskbar) Identity.Set(Handle, "PqpNavi.Test", Text);
        }
        protected override void OnHandleDestroyed(EventArgs e)
        {
            if (taskbar) Identity.Set(Handle, null, null);
            base.OnHandleDestroyed(e);
        }
        protected override bool ShowWithoutActivation => true;
        protected override CreateParams CreateParams
        {
            get
            {
                var flags = base.CreateParams;
                const int NoActivate = 0x08000000, AppWindow = 0x00040000;
                flags.ExStyle |= NoActivate | (taskbar ? AppWindow : 0);
                return flags;
            }
        }
        protected override void WndProc(ref Message message)
        {
            const int MouseActivate = 0x21, NoActivate = 3, Hotkey = 0x312, CaptionDown = 0xA1, CaptionDouble = 0xA3,
                CaptionRight = 0xA4, Caption = 2;
            if (message.Msg == MouseActivate) { message.Result = (IntPtr)NoActivate; return; }
            // Moving the window by its caption would make it the active window.
            if ((message.Msg == CaptionDown || message.Msg == CaptionDouble || message.Msg == CaptionRight)
                && message.WParam == (IntPtr)Caption) return;
            if (message.Msg == Hotkey && message.WParam == (IntPtr)ReturnKey) { OnHotkey?.Invoke(); return; }
            base.WndProc(ref message);
        }
        public Button Action(string text, Rectangle bounds, Action click)
        {
            var button = new Button { Text = text, Bounds = bounds, TabStop = false, UseVisualStyleBackColor = true };
            button.Click += (_, _) => click();
            Controls.Add(button);
            return button;
        }
    }

    sealed class Progress
    {
        static readonly Regex Route = new Regex(@"^ROUTE slot=0 .* active=1 calc=0 .* n=[1-9]\d* .* rem=(\d+(?:\.\d+)?) ");
        static readonly Regex Distance = new Regex(@" ([0-9.]+) m to target, ");
        static readonly Regex Cue = new Regex(@"^CUE gt=\d+ event=(\w+) .* audible=1$");
        static readonly Dictionary<string, string> Cues = new Dictionary<string, string>
        {
            ["gps_connected"] = "GPS 연결", ["start"] = "안내 시작", ["safe_start"] = "안전 운전",
            ["recompute"] = "경로 재탐색", ["turn_left"] = "좌회전", ["turn_right"] = "우회전",
            ["keep_left"] = "왼쪽 길", ["keep_right"] = "오른쪽 길", ["u_turn"] = "유턴",
            ["lane_left"] = "왼쪽 차로", ["lane_right"] = "오른쪽 차로",
            ["destination"] = "목적지", ["arrive"] = "도착", ["continue_straight"] = "직진",
            ["overpass"] = "고가도로", ["underpass"] = "지하차도", ["tunnel"] = "터널",
            ["highway_enter"] = "고속도로 진입", ["exit_left"] = "왼쪽 출구", ["exit_right"] = "오른쪽 출구",
            ["roundabout"] = "회전교차로", ["rotary"] = "로터리", ["sharp_curve"] = "급커브",
            ["toll"] = "요금소", ["speeding"] = "과속", ["red_light_camera"] = "신호 단속"
        };
        string stage = "시작 중", remaining = "–", cue = "–", result = "–";
        bool courseDone, routeDistance;

        public void Read(string line)
        {
            var match = Cue.Match(line);
            if (match.Success)
                cue = Cues.TryGetValue(match.Groups[1].Value, out var label) ? label : "음성 안내";
            if (courseDone) return;
            match = Route.Match(line);
            if (match.Success)
            {
                routeDistance = true;
                remaining = match.Groups[1].Value + " m";
            }
            else if (line.StartsWith("ROUTE slot=0 ", StringComparison.Ordinal))
            {
                routeDistance = false;
                remaining = "–";
            }
            else if (line.StartsWith("IMAGE ", StringComparison.Ordinal)) stage = "게임 불러오는 중";
            else if (line.StartsWith("TESTPAD ", StringComparison.Ordinal) && line.Contains("first screen passed"))
                stage = "게임 실행 중";
            else if (line.StartsWith("COURSE ", StringComparison.Ordinal))
            {
                if (line.Contains(" verdict: course "))
                {
                    courseDone = true;
                    stage = "완료";
                    result = line.EndsWith("PASS", StringComparison.Ordinal) ? "통과" : "실패";
                    if (result == "통과") remaining = "0 m";
                }
                else if (line.Contains(" start: ")) stage = "코스 준비";
                else if (line.Contains(" waypoint verified:")) stage = "경로 계산";
                else if (line.Contains(" called: TASK_VEHICLE_DRIVE_TO_COORD") || line.Contains(" driving:"))
                {
                    stage = "주행 중";
                    match = Distance.Match(line);
                    if (!routeDistance && match.Success) remaining = match.Groups[1].Value + " m (직선)";
                }
            }
        }

        public string Display(TimeSpan elapsed) =>
            $"단계  {stage}\r\n남은 거리  {remaining}\r\n마지막 안내  {cue}\r\n경과 시간  {elapsed:hh\\:mm\\:ss}\r\n결과  {result}";
    }
}
