// What watch.swift does, for a Linux desktop with X11: the same task as JSON on the command line, the same line of JSON as
// the answer. X11 says itself when something is drawn (XDamage), so every change is recorded and no dot is needed.
//   g++ -O3 -std=c++20 -o watch watch.cpp -lX11 -lXext -lXdamage -lXtst -lpthread    needs nlohmann-json3-dev, tesseract, imagemagick
// It takes one thing more: "server": [parts of command lines], whose processes, with what they started, are also counted
// by themselves. A step {"launch": [program, words], "environment": {...}} starts a program, {"click": [0.5, 0.6]} presses
// there, in parts of the window; "cmd" is the control key. "counter": a file with a number of bytes that grows; "received"
// is then how many MB it had grown by, after so many ms.
#include <X11/XKBlib.h>
#include <X11/Xatom.h>
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/extensions/XShm.h>
#include <X11/extensions/XTest.h>
#include <X11/extensions/Xdamage.h>
#include <X11/keysym.h>
#include <dirent.h>
#include <fcntl.h>
#include <pthread.h>
#include <sched.h>
#include <sys/ipc.h>
#include <sys/shm.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <functional>
#include <iostream>
#include <map>
#include <mutex>
#include <nlohmann/json.hpp>
#include <set>
#include <sstream>
#include <thread>
using json = nlohmann::json;
using std::string, std::vector, std::map, std::set;

double now() { return std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now().time_since_epoch()).count(); }
void rest(double ms) { if (ms > 0) std::this_thread::sleep_for(std::chrono::duration<double, std::milli>(ms)); }
double round1(double v) { return std::round(v * 10) / 10; }
string slurp(const string& path) { std::ifstream in(path, std::ios::binary); std::ostringstream all; all << in.rdbuf(); return all.str(); }
bool any(const string& text, const vector<string>& parts) { return std::any_of(parts.begin(), parts.end(), [&](auto& part) { return text.find(part) != string::npos; }); }

// ---- What the app uses. The processes are its own programs and what they started. The stand-in for an agent is a `node`
// that is not the app's, and is left out with what it started.
struct Spent { double cpu = 0, read = 0, anon = 0; };
struct Seen { string name; bool server; };
vector<string> programs, servers;
map<int, Seen> processes() {
  map<int, int> parent;
  map<int, string> path;
  set<int> mine, agents, server;
  DIR* proc = opendir("/proc");
  while (auto* entry = readdir(proc)) {
    int pid = atoi(entry->d_name);
    if (pid <= 0 || pid == getpid()) continue;
    string at = "/proc/" + std::to_string(pid), stat = slurp(at + "/stat");
    auto close = stat.rfind(')');
    if (close == string::npos) continue;
    char state; int up = 0;
    sscanf(stat.c_str() + close + 2, "%c %d", &state, &up);
    parent[pid] = up;
    char exe[4096]; auto n = readlink((at + "/exe").c_str(), exe, sizeof exe);
    path[pid] = n > 0 ? string(exe, n) : "";
    string command = slurp(at + "/cmdline");
    std::replace(command.begin(), command.end(), '\0', ' ');
    bool own = any(path[pid], programs);
    if (own) mine.insert(pid);
    if (own && any(command, servers)) server.insert(pid);
    if (!own && path[pid].ends_with("/node")) agents.insert(pid);
  }
  closedir(proc);
  auto spread = [&](set<int>& these, const set<int>& but) {
    for (bool more = true; more;) { more = false; for (auto [pid, up] : parent) if (these.count(up) && !these.count(pid) && !but.count(pid)) { these.insert(pid); more = true; } }
  };
  spread(agents, mine); spread(mine, agents); spread(server, agents);
  map<int, Seen> out;
  for (int pid : mine) out[pid] = {path[pid].substr(path[pid].rfind('/') + 1), server.count(pid) > 0};
  return out;
}
double field(const string& text, const char* name) { auto at = text.find(name); return at == string::npos ? 0 : atof(text.c_str() + at + strlen(name)); }
bool spent(int pid, Spent& out) {
  string at = "/proc/" + std::to_string(pid), stat = slurp(at + "/stat");
  auto close = stat.rfind(')');
  if (close == string::npos) return false;
  std::istringstream words(stat.substr(close + 2));
  string word; double user = 0, system = 0;
  for (int i = 3; words >> word && i <= 15; i++) { if (i == 14) user = atof(word.c_str()); if (i == 15) system = atof(word.c_str()); }
  static const double tick = 1000.0 / sysconf(_SC_CLK_TCK);
  out = {(user + system) * tick, field(slurp(at + "/io"), "read_bytes: ") / 1e6, field(slurp(at + "/status"), "RssAnon:") * 1024 / 1e6};
  return true;
}
struct Part { double cpu = 0, read = 0, anon = 0, whole = 0; };
struct Use { Part all, server; json one = json::object(); };
map<int, Spent> atStart, latest;
map<int, bool> ofServer;
bool measuring = false;
/// `whole` is each page once, shared ones divided among those that share them (PSS). Asking for it holds the process up,
/// so it is not asked for while something is timed: there only the pages of its own are counted.
Use use(bool whole) {
  Use sum;
  for (auto& [pid, seen] : processes()) {
    Spent one;
    if (!spent(pid, one)) continue;
    if (!atStart.count(pid)) atStart[pid] = measuring ? Spent{} : one;
    latest[pid] = one;
    ofServer[pid] = seen.server;
    double pages = whole ? field(slurp("/proc/" + std::to_string(pid) + "/smaps_rollup"), "\nPss:") * 1024 / 1e6 : 0;
    for (Part* part : {&sum.all, seen.server ? &sum.server : nullptr}) if (part) { part->anon += one.anon; part->whole += pages; }
    if (whole) sum.one[seen.name + (seen.server ? " (server) " : " ") + std::to_string(pid)] = std::round(pages);
  }
  // One that has ended keeps what it had used when it was last looked at.
  for (auto& [pid, one] : latest)
    for (Part* part : {&sum.all, ofServer[pid] ? &sum.server : nullptr}) if (part) { part->cpu += one.cpu - atStart[pid].cpu; part->read += one.read - atStart[pid].read; }
  return sum;
}

// ---- The screen
struct Box { int x, y, w, h; };
bool ownWindow(Display* d, Box& out) {
  Window root = DefaultRootWindow(d);
  Atom type; int format; unsigned long n = 0, left; unsigned char* data = nullptr;
  if (XGetWindowProperty(d, root, XInternAtom(d, "_NET_CLIENT_LIST", False), 0, 1024, False, XA_WINDOW, &type, &format, &n, &left, &data) != Success || !data) return false;
  auto mine = processes();
  long best = 0;
  for (unsigned long i = 0; i < n; i++) {
    Window window = ((Window*)data)[i];
    XWindowAttributes at;
    unsigned char* owner = nullptr; unsigned long m = 0;
    if (!XGetWindowAttributes(d, window, &at) || at.map_state != IsViewable || at.width <= 300) continue;
    XGetWindowProperty(d, window, XInternAtom(d, "_NET_WM_PID", False), 0, 1, False, XA_CARDINAL, &type, &format, &m, &left, &owner);
    bool own = owner && m && mine.count(int(*(unsigned long*)owner));
    if (owner) XFree(owner);
    if (!own || long(at.width) * at.height <= best) continue;
    Window child;
    best = long(at.width) * at.height;
    XTranslateCoordinates(d, window, root, 0, 0, &out.x, &out.y, &child);
    out.w = at.width; out.h = at.height;
  }
  XFree(data);
  return best > 0;
}
string plain(const string& text) { string out; for (unsigned char c : text) if (isalnum(c)) out += char(tolower(c)); return out; }
string output(const string& command) { string all; char some[4096]; FILE* in = popen(command.c_str(), "r"); for (size_t n; (n = fread(some, 1, sizeof some, in));) all.append(some, n); pclose(in); return all; }

Display* hands;
void click(double x, double y) {
  Box window{0, 0, 0, 0};
  if (!ownWindow(hands, window)) throw std::runtime_error("no window to click in");
  XTestFakeMotionEvent(hands, 0, int(window.x + window.w * x), int(window.y + window.h * y), 0); XFlush(hands); rest(300);
  XTestFakeButtonEvent(hands, 1, True, 0); XFlush(hands); rest(60);
  XTestFakeButtonEvent(hands, 1, False, 0); XFlush(hands);
}

// ---- The keyboard and the mouse
void tap(KeySym symbol, bool control = false, bool shift = false) {
  KeyCode code = XKeysymToKeycode(hands, symbol);
  if (!code) throw std::runtime_error("no such key");
  if (XkbKeycodeToKeysym(hands, code, 0, 0) != symbol && XkbKeycodeToKeysym(hands, code, 0, 1) == symbol) shift = true;
  KeyCode ctrl = XKeysymToKeycode(hands, XK_Control_L), up = XKeysymToKeycode(hands, XK_Shift_L);
  auto turn = [&](KeyCode key, bool down) { XTestFakeKeyEvent(hands, key, down, 0); XFlush(hands); rest(4); };
  if (control) turn(ctrl, true);
  if (shift) turn(up, true);
  turn(code, true); turn(code, false);
  if (shift) turn(up, false);
  if (control) turn(ctrl, false);
}
void key(const string& combination) {
  bool control = false, shift = false;
  std::istringstream parts(combination);
  string part, last;
  while (std::getline(parts, part, '+')) { if (part == "cmd" || part == "ctrl") control = true; else if (part == "shift") shift = true; last = part; }
  static const map<string, KeySym> named{{"return", XK_Return}, {"escape", XK_Escape}, {"delete", XK_BackSpace}, {"end", XK_End}, {"tab", XK_Tab}};
  tap(named.count(last) ? named.at(last) : KeySym(last[0]), control, shift);
}
vector<double> pressed;
// ---- Waiting for what an earlier task kept a picture of, as in watch.swift.
constexpr int WIDTH = 640;
/// Text and signs: what differs from most of its own line, so that a marked row or another shade of the page is the same.
vector<bool> ink(const vector<uint8_t>& grey, int W, const vector<double>& look) {
  int H = int(grey.size()) / W, x0 = int(W * look[0]), x1 = int(W * (look[0] + look[2])), y0 = int(H * look[1]), y1 = int(H * (look[1] + look[3]));
  vector<bool> found(grey.size());
  for (int y = y0; y < y1; y++) {
    vector<uint8_t> line(grey.begin() + y * W + x0, grey.begin() + y * W + x1);
    std::nth_element(line.begin(), line.begin() + line.size() / 2, line.end());
    int usual = line[line.size() / 2];
    for (int x = x0; x < x1; x++) found[y * W + x] = std::abs(int(grey[y * W + x]) - usual) > 25;
  }
  return found;
}
struct Frame { double at; vector<uint8_t> grey; };
/// The picture that was recorded last.
std::function<Frame()> latestPicture;
/// Whether the text of a kept picture stands on the screen now, and since which moment it was seen, or less than nothing: at
/// least four fifths of it, because the times in the list go on.
std::function<double()> stands(const string& file, const vector<double>& look) {
  string kept = slurp(file);
  auto wanted = ink(vector<uint8_t>(kept.begin(), kept.end()), WIDTH, look);
  long all = std::count(wanted.begin(), wanted.end(), true);
  if (all <= 200 || !latestPicture) throw std::runtime_error("no text in " + file);
  return [=] {
    auto now = latestPicture();
    if (now.grey.size() != wanted.size()) return -1.0;
    auto here = ink(now.grey, WIDTH, look);
    long both = 0;
    for (size_t i = 0; i < here.size(); i++) both += here[i] && wanted[i];
    return both * 5 >= all * 4 ? now.at : -1.0;
  };
}
/// When the task began and ends, when what it waited for was there, and how often the key was pressed until it did something.
double taskBegan = 0, taskEnds = 0, came = -1;
int presses = 0;
/// As in watch.swift: how long from one turn of the wheel to the next, how late each came, and when the last scrolling began.
constexpr double TURN = 1000.0 / 60;
vector<double> late;
double wheeled = 0;
/// Before everything else that wants the processor, if the system allows it. If not, `late` tells.
void wheel(int button, double seconds) {
  sched_param first{}, usual{};
  first.sched_priority = 1;
  bool ahead = pthread_setschedparam(pthread_self(), SCHED_RR, &first) == 0;
  late.clear();
  wheeled = now();
  for (int i = 0; i < int(std::lround(seconds * 60)); i++) {
    double due = wheeled + i * TURN;
    rest(due - now());
    late.push_back(now() - due);
    XTestFakeButtonEvent(hands, button, True, 0); XTestFakeButtonEvent(hands, button, False, 0); XFlush(hands);
  }
  rest(wheeled + seconds * 1000 - now());
  if (ahead) pthread_setschedparam(pthread_self(), SCHED_OTHER, &usual);
}
void perform(const json& step) {
  if (step.contains("until")) {
    auto there = stands(step["until"], step["look"]);
    for (double from = now(); came < 0 && now() - from < step["most"].get<double>();) { if (double at = there(); at >= 0) came = at - taskBegan; else rest(8); }
  }
  if (step.contains("unless")) {
    auto there = stands(step["unless"], step["look"]);
    while (there() < 0 && now() < taskEnds - 2000) {
      key(step["key"]);
      presses++;
      for (double from = now(); now() - from < step["every"].get<double>() && there() < 0;) rest(8);
    }
  } else if (step.contains("key")) key(step["key"]);
  if (step.contains("click")) click(step["click"][0], step["click"][1]);
  if (step.contains("type")) for (char c : step["type"].get<string>()) tap(KeySym(c));
  if (step.contains("keys")) for (char c : step["keys"].get<string>()) { double at = now(); pressed.push_back(at); tap(KeySym(c)); rest(step.value("every", 150) - (now() - at)); }
  if (step.contains("wait")) rest(step["wait"].get<double>());
  if (step.contains("scroll")) wheel(step["scroll"].get<int>() > 0 ? 4 : 5, step["for"]);
  if (step.contains("launch")) {
    vector<string> words = step["launch"];
    vector<char*> given;
    for (auto& word : words) given.push_back(word.data());
    given.push_back(nullptr);
    json environment = step.value("environment", json::object());
    if (fork() == 0) {
      setsid();
      int nowhere = open("/dev/null", O_RDWR), log = open(step.value("log", "/dev/null").c_str(), O_WRONLY | O_CREAT | O_APPEND, 0600);
      dup2(nowhere, 0); dup2(log, 1); dup2(log, 2);
      for (int fd = 3; fd < 256; fd++) close(fd);
      for (auto& [name, value] : environment.items()) setenv(name.c_str(), value.get<string>().c_str(), 1);
      execvp(given[0], given.data());
      _exit(127);
    }
  }
}

// ---- The recording
struct Tape {
  Display* d = XOpenDisplay(nullptr);
  Box area; int W, H;
  XShmSegmentInfo shared{}; XImage* image; vector<Frame> frames; std::atomic<bool> on{true}; std::thread worker;
  int events, errors; Damage damage;
  std::mutex lock;
  vector<int> column;
  Tape(Box area, int W) : area(area), W(std::min(W, area.w)) {
    H = int(double(this->W) * area.h / area.w);
    int screen = DefaultScreen(d);
    image = XShmCreateImage(d, DefaultVisual(d, screen), DefaultDepth(d, screen), ZPixmap, nullptr, &shared, area.w, area.h);
    shared.shmid = shmget(IPC_PRIVATE, size_t(image->bytes_per_line) * area.h, IPC_CREAT | 0600);
    shared.shmaddr = image->data = (char*)shmat(shared.shmid, nullptr, 0);
    XShmAttach(d, &shared); XSync(d, False);
    shmctl(shared.shmid, IPC_RMID, nullptr);
    for (int x = 0; x < area.w; x++) column.push_back(int(long(x) * this->W / area.w));
    XDamageQueryExtension(d, &events, &errors);
    damage = XDamageCreate(d, DefaultRootWindow(d), XDamageReportNonEmpty);
    take();
    worker = std::thread([this] { record(); });
  }
  void take() {
    XDamageSubtract(d, damage, None, None);
    XShmGetImage(d, DefaultRootWindow(d), image, area.x, area.y, AllPlanes);
    double at = now();
    vector<uint32_t> sum(size_t(W) * H), count(size_t(W) * H);
    for (int y = 0; y < area.h; y++) {
      int row = std::min(H - 1, int(long(y) * H / area.h)) * W;
      auto* line = (const uint8_t*)image->data + size_t(y) * image->bytes_per_line;
      for (int x = 0; x < area.w; x++) { auto* p = line + x * 4; int to = row + column[x]; sum[to] += (p[0] + 2 * p[1] + p[2]) >> 2; count[to]++; }
    }
    vector<uint8_t> grey(sum.size());
    for (size_t i = 0; i < sum.size(); i++) grey[i] = uint8_t(sum[i] / std::max(1u, count[i]));
    // Something else on the screen was drawn, or the same again.
    std::lock_guard held(lock);
    if (frames.empty() || frames.back().grey != grey) frames.push_back({at, std::move(grey)});
  }
  void record() {
    double last = 0;
    while (on) {
      bool drawn = false;
      while (XPending(d)) { XEvent event; XNextEvent(d, &event); drawn |= event.type == events + XDamageNotify; }
      if (!drawn) { rest(1); continue; }
      rest(8 - (now() - last));  // no more than 120 pictures a second
      last = now();
      take();
    }
  }
  void stop() { on = false; worker.join(); }
};
void picture(const vector<uint8_t>& grey, int w, int h, const string& file) {
  FILE* out = popen(("convert pgm:- '" + file + "'").c_str(), "w");
  fprintf(out, "P5\n%d %d\n255\n", w, h);
  fwrite(grey.data(), 1, grey.size(), out);
  pclose(out);
}
/// Whether the page has moved from one picture to another, each given as its lines: the same rule as watch.swift's.
bool pageMoved(const vector<int>& was, const vector<int>& now) {
  map<int, int> often;
  for (int one : was) often[one]++;
  if (often.empty()) return false;
  int empty = std::max_element(often.begin(), often.end(), [](auto& a, auto& b) { return std::pair(a.second, a.first) < std::pair(b.second, b.first); })->first, written = 0, others = 0;
  for (size_t y = 0; y < now.size(); y++) if (std::abs(was[y] - empty) > 200 || std::abs(now[y] - empty) > 200) { written++; others += std::abs(was[y] - now[y]) > 100; }
  return written && others * 2 >= written;
}
int main(int count, char** words) try {
  // As `watch rule <file>` of watch.swift.
  if (count == 3 && string(words[1]) == "rule") {
    json found = json::array();
    for (auto& tape : json::parse(slurp(words[2]))) {
      vector<vector<int>> pictures = tape["pictures"];
      json moves = json::array();
      for (size_t i = 1, was = 0; i < pictures.size(); i++) if (pageMoved(pictures[was], pictures[i])) { moves.push_back(i); was = i; }
      found.push_back(moves);
    }
    std::cout << found << std::endl;
    return 0;
  }
  if (count != 2) throw std::runtime_error("watch '<JSON>'");
  // A window can go while it is looked at.
  XSetErrorHandler([](Display*, XErrorEvent*) { return 0; });
  json given = json::parse(words[1]);
  string name = given["name"];
  double seconds = given["seconds"];
  programs = given["programs"];
  servers = given.value("server", vector<string>{});
  json steps = given.value("do", json::array()), expect = given.value("expect", json::array());
  auto has = [&](const char* what) { return std::any_of(steps.begin(), steps.end(), [&](auto& step) { return step.contains(what); }); };
  bool launches = has("launch"), hidden = given.value("hidden", false);
  hands = XOpenDisplay(nullptr);
  if (!hands) throw std::runtime_error("no display");
  Box area{0, 0, DisplayWidth(hands, 0), DisplayHeight(hands, 0)};
  if (!launches && !hidden) {
    if (!ownWindow(hands, area)) { std::cout << json{{"name", name}, {"error", "no window"}} << std::endl; return 1; }
    // The mouse rests over the conversation, where the wheel turns.
    XTestFakeMotionEvent(hands, 0, int(area.x + area.w * 0.55), int(area.y + area.h * 0.45), 0);
    XFlush(hands);
  }
  Box whole = area;
  if (given.contains("crop")) { vector<double> c = given["crop"]; area = {int(whole.x + whole.w * c[0]), int(whole.y + whole.h * c[1]), int(whole.w * c[2]), int(whole.h * c[3])}; }
  json beforeSteps = given.value("before", json::array());
  for (auto& step : beforeSteps) perform(step);

  Tape tape(area, given.value("width", WIDTH));
  latestPicture = [&] { std::lock_guard held(tape.lock); return tape.frames.back(); };
  rest(300);
  Use before = use(true);
  measuring = true;
  double start = now(), peak = before.all.anon, serverPeak = before.server.anon;
  taskBegan = start; taskEnds = start + seconds * 1000;
  std::atomic<bool> looking{true};
  std::thread looks([&] {
    for (double next = start + 400; looking; next += 500) {
      while (looking && now() < next) rest(20);
      if (!looking) break;
      Use one = use(false);
      peak = std::max(peak, one.all.anon); serverPeak = std::max(serverPeak, one.server.anon);
    }
  });
  string counter = given.value("counter", "");
  auto counted = [&] { double bytes = 0; std::ifstream(counter) >> bytes; return bytes; };
  json received = json::array();
  std::thread counts([&, from = counter.empty() ? 0 : counted()] {
    for (double said = 0; !counter.empty() && looking; rest(20)) {
      double bytes = counted() - from;
      if (bytes - said >= 10'000) { said = bytes; received.push_back({std::round(now() - start), std::round(bytes / 1e4) / 100}); }
    }
  });
  // Here three threads run: an error has to be said before they are left.
  for (auto& step : steps) try { perform(step); } catch (const std::exception& error) { std::cerr << error.what() << std::endl; _exit(1); }
  double done = now();
  rest(seconds * 1000 - (now() - start));
  looking = false; looks.join(); counts.join();
  double took = now() - start;
  tape.stop();
  Use after = use(true);
  // For the words that have to be there: now, before an answer begins or the pictures are compared.
  string shot;
  if (!expect.empty()) {
    Box window = whole;
    ownWindow(hands, window);
    shot = std::filesystem::temp_directory_path() / ("watch-" + std::to_string(getpid()) + ".png");
    output("import -window root -crop " + std::to_string(window.w) + "x" + std::to_string(window.h) + "+" + std::to_string(window.x) + "+" + std::to_string(window.y) + " +repage " + shot);
  }

  // The most at one time: its own pages then, and the shared ones as they are now.
  auto most = [](double anon, const Part& at) { return std::round(std::max(anon, at.anon) + std::max(0.0, at.whole - at.anon)); };
  json out{{"name", name}, {"window", std::to_string(whole.w) + "x" + std::to_string(whole.h)}, {"seconds", round1(took / 1000)}, {"cpu_ms", std::round(after.all.cpu)},
    {"mb_before", std::round(before.all.whole)}, {"mb_after", std::round(after.all.whole)}, {"mb_peak", most(peak, after.all)}, {"read_mb", round1(after.all.read)}, {"processes", after.one}};
  out["server"] = {{"cpu_ms", std::round(after.server.cpu)}, {"mb_after", std::round(after.server.whole)}, {"mb_peak", most(serverPeak, after.server)}};

  if (!counter.empty()) out["received"] = received;

  auto& frames = tape.frames;
  int W = tape.W, H = tape.H;
  vector<const Frame*> later;
  const Frame* first = &frames.front();
  for (auto& frame : frames) if (frame.at >= start) later.push_back(&frame); else first = &frame;
  const Frame* last = &frames.back();
  out["frames"] = later.size();
  if (came >= 0) out["came_ms"] = round1(came);
  if (presses) out["presses"] = presses;
  if (given.contains("keep")) std::ofstream(given["keep"].get<string>(), std::ios::binary).write((const char*)last->grey.data(), std::streamsize(last->grey.size()));
  // Where the window stands, in parts of the screen.
  if (Box at; launches && ownWindow(hands, at)) out["place"] = {double(at.x) / area.w, double(at.y) / area.h, double(at.w) / area.w, double(at.h) / area.h};
  string folder = given.value("pictures", "");
  if (!folder.empty()) std::filesystem::create_directories(folder);
  if (hidden) {
  } else if (pressed.empty()) {
    // Where the conversation stands: right of the list, under the bar at the top, above the message field.
    vector<double> look = given.value("look", launches || given.contains("crop") ? vector<double>{0, 0, 1, 1} : vector<double>{0.30, 0.10, 0.66, 0.68});
    int x0 = int(W * look[0]), x1 = int(W * (look[0] + look[2])), y0 = int(H * look[1]), y1 = int(H * (look[1] + look[3]));
    auto apart = [&](const Frame* a, const Frame* b, int x0, int x1, int y0, int y1) {
      long n = 0;
      for (int y = y0; y < y1; y++) for (int x = x0; x < x1; x++) n += std::abs(int(a->grey[y * W + x]) - int(b->grey[y * W + x])) > 14;
      return double(n) / (double(x1 - x0) * (y1 - y0));
    };
    vector<const Frame*> some;
    for (size_t i = 0; i < later.size(); i++) if (later.size() <= 2400 || i % 2 == 0) some.push_back(later[i]);
    vector<double> left;
    int begun = -1;
    for (size_t i = 0; i < some.size(); i++) { left.push_back(apart(some[i], last, x0, x1, y0, y1)); if (begun < 0 && apart(some[i], first, 0, W, 0, H) > 0.0005) begun = int(i); }
    double total = apart(first, last, x0, x1, y0, y1);
    auto at = [&](int i) { return i < 0 ? json(nullptr) : json(round1(some[i]->at - start)); };
    auto stays = [&](double below) { for (int i = int(left.size()) - 1; i >= 0; i--) if (left[i] >= below) return i + 1 < int(left.size()) ? i + 1 : -1; return begun; };
    // The same rule as watch.swift's.
    double nearly = launches ? 0.01 : std::min(std::max(0.01, total * 0.2), total * 0.5);
    int shown = stays(nearly);
    out["changed"] = std::round(total * 1000) / 1000;
    out["first_ms"] = at(begun); out["shown_ms"] = at(shown); out["still_ms"] = at(stays(0.004));
    // The last small thing too, such as a number that comes later.
    out["whole_ms"] = at(stays(0.001));
    // Smaller still, such as a word of four letters: only a text cursor that blinks is less.
    const int fine = stays(0.0005);
    out["fine_ms"] = at(fine);
    if (given.value("dot", false) && (shown < 0 || some[shown]->at - start > seconds * 1000 - 500)) out["error"] = "not finished in " + std::to_string(int(seconds)) + " s";
    // What it waited for never came, or was there without a press: the time is not that of a person who presses.
    if (has("until") && (came < 0 || !presses)) out["error"] = came < 0 ? "the list did not come" : "nothing had to be pressed";
    if (has("scroll")) {
      // Between the list and what stands at the right.
      const vector<double> page{0.30, 0.10, 0.40, 0.60};
      const int top = int(H * page[1]), bottom = int(H * (page[1] + page[3]));
      auto lines = [&](const Frame* frame) {
        vector<int> all;
        for (int y = top; y < bottom; y++) { int sum = 0; for (int x = int(W * page[0]); x < int(W * (page[0] + page[2])); x++) sum += frame->grey[y * W + x]; all.push_back(sum); }
        return all;
      };
      const Frame* standing = first;
      for (auto* frame : later) if (frame->at < wheeled) standing = frame;
      auto was = lines(standing);
      double from = wheeled, moved = -1, longest = 0, stood = 0, bare = 0; int stops = 0, moves = 0, differ = 0;
      auto edge = [&](double at) { double gap = at - from; longest = std::max(longest, gap); if (gap > 50) { stops++; stood += gap; } from = at; };
      for (auto* frame : later) {
        if (frame->at < wheeled || frame->at >= done) continue;
        differ++;
        auto now = lines(frame);
        if (!pageMoved(was, now)) continue;
        if (!moves++) moved = frame->at - wheeled;
        edge(frame->at);
        was = std::move(now);
      }
      edge(done);
      out["page_first_ms"] = moves ? json(round1(moved)) : json(nullptr); out["page_moves"] = moves; out["page_gap_ms"] = std::round(longest); out["page_stops"] = stops; out["page_stood_ms"] = std::round(stood);
      double most = *std::max_element(late.begin(), late.end());
      out["wheel_ms"] = std::round(done - wheeled); out["turns"] = late.size(); out["turn_late_ms"] = round1(most); out["pictures_differ"] = differ;
      // A pause of the wheel is none of the app: with a turn that came when the next was due, the round says nothing.
      if (most > TURN) out["error"] = "the wheel did not keep time: a turn came " + std::to_string(int(std::lround(most))) + " ms late";
      // How long half of the page or more had nothing on it: text that had not come yet.
      for (size_t i = 0; i < later.size() && later[i]->at < done; i++) {
        auto text = ink(later[i]->grey, W, page);
        int most = 0, empty = 0;
        for (int y = top; y < bottom; y++) {
          bool written = std::any_of(text.begin() + y * W, text.begin() + (y + 1) * W, [](bool one) { return one; });
          empty = written ? 0 : empty + 1;
          most = std::max(most, empty);
        }
        if (most * 2 >= bottom - top) bare += (i + 1 < later.size() ? std::min(later[i + 1]->at, done) : done) - later[i]->at;
      }
      out["bare_ms"] = std::round(bare);
    }
    json curve = json::array();
    for (size_t i = 0; i < some.size(); i++) if (i < 40 || i % 8 == 0) curve.push_back({std::round(some[i]->at - start), std::round(left[i] * 1000) / 1000});
    out["curve"] = curve;
    if (!folder.empty()) {
      if (shown >= 0) picture(some[shown]->grey, W, H, folder + "/" + name + "-shown.png");
      if (shown > 0) picture(some[shown - 1]->grey, W, H, folder + "/" + name + "-before.png");
      if (given.value("fine", false)) {
        if (fine >= 0) picture(some[fine]->grey, W, H, folder + "/" + name + "-fine.png");
        if (fine > 0) picture(some[fine - 1]->grey, W, H, folder + "/" + name + "-fine-before.png");
      }
      picture(last->grey, W, H, folder + "/" + name + "-end.png");
    }
  } else {
    // Each letter as in watch.swift: wider than the blinking text cursor, and what is not there by the next one counts whole.
    auto written = [&](const Frame* a, const Frame* b) {
      int from = W, to = -1;
      for (int y = 0; y < H - 12; y++) for (int x = 0; x < W; x++) if (std::abs(int(a->grey[y * W + x]) - int(b->grey[y * W + x])) > 14) { from = std::min(from, x); to = std::max(to, x); }
      return to - from >= 3;
    };
    json late = json::array(); int missed = 0;
    for (size_t i = 0; i < pressed.size(); i++) {
      double at = pressed[i], until = i + 1 < pressed.size() ? pressed[i + 1] : done;
      const Frame* was = nullptr; const Frame* seen = nullptr;
      for (auto& frame : frames) { if (frame.at < at) was = &frame; else if (frame.at < until && was && written(was, &frame)) { seen = &frame; break; } }
      if (!was) continue;
      if (!seen) missed++;
      late.push_back(round1((seen ? seen->at : until) - at));
    }
    out["letters_ms"] = late; out["letters_missed"] = missed;
    if (!folder.empty()) picture(last->grey, W, H, folder + "/" + name + "-end.png");
  }
  // The words that have to be there: without them the time is that of something else, an error or an empty page.
  if (!expect.empty()) {
    string seen;
    json missing = expect;
    for (int size : {200, 300, 100}) {
      if (missing.empty()) break;
      // Line by line, so that words of two places are not taken for one text.
      std::istringstream lines(output("convert " + shot + " -colorspace Gray -resize " + std::to_string(size) + "% png:- | tesseract - - --psm 11 2>/dev/null"));
      for (string line; std::getline(lines, line);) seen += plain(line) + "\n";
      json still = json::array();
      for (auto& one : missing) if (seen.find(plain(one)) == string::npos) still.push_back(one);
      missing = still;
    }
    std::filesystem::remove(shot);
    out["ok"] = missing.empty();
    if (!missing.empty()) { out["missing"] = missing; out["seen"] = seen; }
  }
  json afterSteps = given.value("after", json::array());
  for (auto& step : afterSteps) perform(step);
  std::cout << out << std::endl;
  _exit(0);
} catch (const std::exception& error) {
  std::cerr << error.what() << std::endl;
  return 1;
}
