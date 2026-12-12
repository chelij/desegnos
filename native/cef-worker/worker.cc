#include "include/base/cef_compiler_specific.h"
#include "include/cef_app.h"
#include "include/cef_browser.h"
#include "include/cef_client.h"
#include "include/cef_devtools_message_observer.h"
#include "include/cef_parser.h"
#include "include/cef_render_handler.h"
#include "include/cef_resource_handler.h"
#include "include/cef_scheme.h"
#include "include/cef_task.h"
#include "include/cef_v8.h"

#include <algorithm>
#include <cmath>
#include <condition_variable>
#include <csignal>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <filesystem>
#include <fstream>
#include <limits>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#include <windows.h>

#include "include/cef_sandbox_win.h"
#else
#include <fcntl.h>
#include <unistd.h>
#endif

#ifdef __APPLE__
#import <Cocoa/Cocoa.h>
#include "include/cef_application_mac.h"
#include "include/cef_sandbox_mac.h"
#include "include/wrapper/cef_library_loader.h"

@interface DesegnosCanvasApplication : NSApplication <CefAppProtocol> {
 @private
  BOOL handlingSendEvent_;
}
@end

@implementation DesegnosCanvasApplication
- (BOOL)isHandlingSendEvent {
  return handlingSendEvent_;
}
- (void)setHandlingSendEvent:(BOOL)handling {
  handlingSendEvent_ = handling;
}
- (void)sendEvent:(NSEvent*)event {
  CefScopedSendingEvent sendingEvent;
  [super sendEvent:event];
}
@end
#endif

namespace {
namespace fs = std::filesystem;
using Dict = CefRefPtr<CefDictionaryValue>;

constexpr char kScheme[] = "desegnos-canvas";
constexpr char kHost[] = "editor";
constexpr char kEditorUrl[] = "desegnos-canvas://editor/__editor_canvas__";
constexpr char kBridge[] = "desegnosCanvasIpc";
constexpr size_t kMaxCommand = 64U * 1024 * 1024;
constexpr size_t kMaxPaintBytes = 128U * 1024 * 1024;
constexpr int kMaxView = 16384;

Dict Parse(const std::string& text) {
  auto value = CefParseJSON(text, JSON_PARSER_RFC);
  return value && value->GetType() == VTYPE_DICTIONARY ? value->GetDictionary()
                                                       : nullptr;
}

std::string Get(const Dict& object, const char* key) {
  return object->GetString(key).ToString();
}

std::string Json(const Dict& object) {
  auto value = CefValue::Create();
  value->SetDictionary(object);
  return CefWriteJSON(value, JSON_WRITER_DEFAULT).ToString();
}

// Capture the original stdout pipe and move any Chromium or C runtime logging
// off it before starting CEF (or spawning its subprocesses).
FILE* ProtocolOutput() {
#ifdef _WIN32
  const int descriptor = _dup(_fileno(stdout));
  if (descriptor < 0)
    return nullptr;
  _setmode(descriptor, _O_BINARY);
  SetHandleInformation(reinterpret_cast<HANDLE>(_get_osfhandle(descriptor)),
                       HANDLE_FLAG_INHERIT, 0);
  _dup2(_fileno(stderr), _fileno(stdout));
  return _fdopen(descriptor, "wb");
#else
  const int descriptor = fcntl(STDOUT_FILENO, F_DUPFD_CLOEXEC, 3);
  if (descriptor < 0)
    return nullptr;
  if (dup2(STDERR_FILENO, STDOUT_FILENO) < 0) {
    close(descriptor);
    return nullptr;
  }
  return fdopen(descriptor, "wb");
#endif
}

// No callback performs pipe I/O on CEF's UI thread. If the GPUI process cannot
// keep up, replace queued paint with one complete frame, never a missing delta.
class Wire {
 public:
  explicit Wire(FILE* output) : output_(output), writer_([this] { Write(); }) {}
  ~Wire() {
    {
      std::lock_guard lock(mutex_);
      stopping_ = true;
      available_.notify_one();
    }
    writer_.join();
    fclose(output_);
  }

  void Send(const char* event, const std::string& message = {}) {
    auto object = CefDictionaryValue::Create();
    object->SetString("event", event);
    if (!message.empty())
      object->SetString("message", message);
    std::lock_guard lock(mutex_);
    if (failed_ || queue_.size() >= 1024)
      return;
    queue_.push_back({Json(object), {}});
    available_.notify_one();
  }

  void Paint(int width,
             int height,
             int generation,
             const CefRenderHandler::RectList& dirty,
             const void* buffer) {
    if (width < 1 || height < 1 || width > kMaxView || height > kMaxView)
      return;
    const size_t total = static_cast<size_t>(width) * height * 4;
    if (total > kMaxPaintBytes)
      return;
    std::lock_guard lock(mutex_);
    if (failed_)
      return;
    bool full = width != previous_width_ || height != previous_height_ ||
                generation != previous_generation_ || dirty.size() > 256;
    const auto pending =
        std::find_if(queue_.begin(), queue_.end(),
                     [](const auto& packet) { return !packet.bytes.empty(); });
    if (pending != queue_.end()) {
      queue_.erase(pending);
      full = true;
    }
    bool added = false;
    auto rects = CefListValue::Create();
    std::vector<unsigned char> bytes;
    auto append = [&](const CefRect& rect) {
      if (rect.width <= 0 || rect.height <= 0 || rect.x < 0 || rect.y < 0 ||
          rect.x >= width || rect.y >= height || rect.width > width - rect.x ||
          rect.height > height - rect.y)
        return;
      const size_t row_bytes = static_cast<size_t>(rect.width) * 4;
      const size_t rect_bytes = row_bytes * rect.height;
      if (rect_bytes > total - bytes.size())
        return;
      auto coordinates = CefListValue::Create();
      coordinates->SetInt(0, rect.x);
      coordinates->SetInt(1, rect.y);
      coordinates->SetInt(2, rect.width);
      coordinates->SetInt(3, rect.height);
      rects->SetList(rects->GetSize(), coordinates);
      const size_t start = bytes.size();
      bytes.resize(start + rect_bytes);
      const auto* source = static_cast<const unsigned char*>(buffer);
      if (rect.x == 0 && rect.width == width) {
        memcpy(bytes.data() + start,
               source + static_cast<size_t>(rect.y) * row_bytes, rect_bytes);
      } else {
        for (int row = 0; row < rect.height; ++row) {
          const size_t offset =
              (static_cast<size_t>(rect.y + row) * width + rect.x) * 4;
          memcpy(bytes.data() + start + row * row_bytes, source + offset,
                 row_bytes);
        }
      }
      added = true;
    };
    if (!full) {
      for (const auto& rect : dirty) {
        const size_t before = bytes.size();
        append(rect);
        if (before == bytes.size()) {
          full = true;
          break;
        }
      }
    }
    if (full) {
      rects->Clear();
      bytes.clear();
      append(CefRect(0, 0, width, height));
    }
    if (!added || bytes.empty())
      return;
    previous_width_ = width;
    previous_height_ = height;
    previous_generation_ = generation;
    auto event = CefDictionaryValue::Create();
    event->SetString("event", "paint");
    if (paint_serial_ == std::numeric_limits<int>::max())
      paint_serial_ = 0;
    event->SetInt("serial", ++paint_serial_);
    event->SetInt("generation", generation);
    event->SetInt("width", width);
    event->SetInt("height", height);
    event->SetInt("bytes", static_cast<int>(bytes.size()));
    event->SetList("rects", rects);
    queue_.push_back({Json(event), std::move(bytes)});
    available_.notify_one();
  }

 private:
  struct Packet {
    std::string header;
    std::vector<unsigned char> bytes;
  };

  void Write() {
    while (true) {
      Packet packet;
      {
        std::unique_lock lock(mutex_);
        available_.wait(lock, [this] { return stopping_ || !queue_.empty(); });
        if (queue_.empty())
          return;
        packet = std::move(queue_.front());
        queue_.pop_front();
      }
      if (fwrite(packet.header.data(), 1, packet.header.size(), output_) !=
              packet.header.size() ||
          fputc('\n', output_) == EOF ||
          (!packet.bytes.empty() &&
           fwrite(packet.bytes.data(), 1, packet.bytes.size(), output_) !=
               packet.bytes.size()) ||
          fflush(output_) != 0) {
        std::lock_guard lock(mutex_);
        failed_ = true;
        queue_.clear();
        return;
      }
    }
  }

  FILE* const output_;
  std::mutex mutex_;
  std::condition_variable available_;
  std::deque<Packet> queue_;
  bool stopping_ = false;
  bool failed_ = false;
  int paint_serial_ = 0;
  int previous_width_ = 0;
  int previous_height_ = 0;
  int previous_generation_ = 0;
  std::thread writer_;
};

std::string EditorPath(const CefString& url) {
  CefURLParts parts;
  if (!CefParseURL(url, parts) || CefString(&parts.scheme) != kScheme ||
      CefString(&parts.host) != kHost || !CefString(&parts.port).empty() ||
      !CefString(&parts.username).empty() ||
      !CefString(&parts.password).empty())
    return {};
  return CefString(&parts.path).ToString();
}

bool Within(const fs::path& root, const fs::path& child) {
  auto match =
      std::mismatch(root.begin(), root.end(), child.begin(), child.end());
  return match.first == root.end() && match.second != child.end();
}

struct Asset {
  fs::path file;
  std::string mime;
};

class Mount {
 public:
  Mount(fs::path root, std::string csp)
      : root_(std::move(root)), csp_(std::move(csp)) {}
  bool Replace(const Dict& entries) {
    if (!entries || entries->GetSize() > 100000)
      return false;
    std::unordered_map<std::string, Asset> next;
    CefDictionaryValue::KeyList paths;
    entries->GetKeys(paths);
    for (const auto& key : paths) {
      const auto path = key.ToString();
      auto metadata = entries->GetDictionary(key);
      if (!metadata || path.empty() || path[0] != '/' ||
          path.find_first_of("\\?#\r\n") != std::string::npos ||
          path.size() > 4096)
        return false;
      const auto name = fs::u8path(Get(metadata, "file"));
      const std::string mime = Get(metadata, "mime");
      if (name.empty() || name.is_absolute() || name.has_root_name() ||
          mime.empty() || mime.size() > 256 ||
          mime.find_first_of("\r\n") != std::string::npos) {
        return false;
      }
      std::error_code error;
      const auto file = fs::canonical(root_ / name, error);
      if (error || !Within(root_, file) || !fs::is_regular_file(file, error) ||
          error)
        return false;
      next.emplace(path, Asset{file, mime});
    }
    std::lock_guard lock(mutex_);
    assets_.swap(next);
    return true;
  }

  Asset Lookup(const std::string& path) {
    std::lock_guard lock(mutex_);
    const auto entry = assets_.find(path);
    return entry != assets_.end() ? entry->second : Asset{};
  }

  const std::string& Csp() const { return csp_; }

 private:
  const fs::path root_;
  const std::string csp_;
  std::mutex mutex_;
  std::unordered_map<std::string, Asset> assets_;
};

class Resource final : public CefResourceHandler {
 public:
  Resource(Asset asset, std::string csp, bool head)
      : asset_(std::move(asset)), csp_(std::move(csp)), head_(head) {}

  bool Open(CefRefPtr<CefRequest>,
            bool& handle,
            CefRefPtr<CefCallback>) override {
    handle = true;
    if (!asset_.file.empty()) {
      file_.open(asset_.file, std::ios::binary | std::ios::ate);
      if (file_) {
        length_ = static_cast<int64_t>(file_.tellg());
        file_.seekg(0);
      }
    }
    return true;
  }

  void GetResponseHeaders(CefRefPtr<CefResponse> response,
                          int64_t& length,
                          CefString&) override {
    response->SetStatus(length_ >= 0 ? 200 : 404);
    const auto mime = length_ >= 0 ? asset_.mime : "text/plain";
    response->SetMimeType(mime.substr(0, mime.find(';')));
    if (mime.find("charset=utf-8") != std::string::npos)
      response->SetCharset("utf-8");
    response->SetHeaderByName("Content-Security-Policy", csp_, true);
    response->SetHeaderByName("X-Content-Type-Options", "nosniff", true);
    response->SetHeaderByName("Access-Control-Allow-Origin", "*", true);
    response->SetHeaderByName("Cache-Control", "no-store", true);
    length = head_ || length_ < 0 ? 0 : length_;
  }

  bool Read(void* output,
            int capacity,
            int& read,
            CefRefPtr<CefResourceReadCallback>) override {
    read = 0;
    if (head_ || !file_ || capacity <= 0)
      return false;
    file_.read(static_cast<char*>(output), capacity);
    read = static_cast<int>(file_.gcount());
    return read > 0;
  }

  bool Skip(int64_t count,
            int64_t& skipped,
            CefRefPtr<CefResourceSkipCallback>) override {
    skipped = 0;
    if (!file_ || head_ || count <= 0)
      return false;
    const auto pos = static_cast<int64_t>(file_.tellg());
    if (pos < 0 || pos >= length_)
      return false;
    const auto allowed = std::min(count, length_ - pos);
    if (!file_.seekg(allowed, std::ios::cur))
      return false;
    skipped = allowed;
    return true;
  }

  void Cancel() override { file_.close(); }

 private:
  const Asset asset_;
  const std::string csp_;
  const bool head_;
  std::ifstream file_;
  int64_t length_ = -1;
  IMPLEMENT_REFCOUNTING(Resource);
};

class Factory final : public CefSchemeHandlerFactory {
 public:
  explicit Factory(std::shared_ptr<Mount> mount) : mount_(std::move(mount)) {}
  CefRefPtr<CefResourceHandler> Create(CefRefPtr<CefBrowser>,
                                       CefRefPtr<CefFrame>,
                                       const CefString&,
                                       CefRefPtr<CefRequest> request) override {
    const auto method = request->GetMethod();
    auto path = EditorPath(request->GetURL());
    if (path.empty() || (method != "GET" && method != "HEAD"))
      return nullptr;
    return new Resource(mount_->Lookup(path), mount_->Csp(), method == "HEAD");
  }

 private:
  const std::shared_ptr<Mount> mount_;
  IMPLEMENT_REFCOUNTING(Factory);
};

class Bridge final : public CefV8Handler {
 public:
  bool Execute(const CefString&,
               CefRefPtr<CefV8Value>,
               const CefV8ValueList& arguments,
               CefRefPtr<CefV8Value>& result,
               CefString&) override {
    auto context = CefV8Context::GetEnteredContext();
    auto frame = context ? context->GetFrame() : nullptr;
    if (frame && frame->IsMain() && frame->GetURL() == kEditorUrl &&
        arguments.size() == 1 && arguments[0]->IsString()) {
      const auto message = arguments[0]->GetStringValue();
      if (message.size() <= 65536) {
        auto request = CefProcessMessage::Create(kBridge);
        request->GetArgumentList()->SetString(0, message);
        frame->SendProcessMessage(PID_BROWSER, request);
      }
    }
    result = CefV8Value::CreateUndefined();
    return true;
  }

 private:
  IMPLEMENT_REFCOUNTING(Bridge);
};

class App final : public CefApp, public CefRenderProcessHandler {
 public:
  void SetInitialDark(bool dark) { initial_dark_ = dark; }

  void OnRegisterCustomSchemes(
      CefRawPtr<CefSchemeRegistrar> registrar) override {
    registrar->AddCustomScheme(kScheme, CEF_SCHEME_OPTION_STANDARD |
                                            CEF_SCHEME_OPTION_SECURE |
                                            CEF_SCHEME_OPTION_CORS_ENABLED |
                                            CEF_SCHEME_OPTION_FETCH_ENABLED);
  }

  void OnBeforeCommandLineProcessing(
      const CefString& process,
      CefRefPtr<CefCommandLine> command) override {
    if (!process.empty())
      return;
    if (initial_dark_)
      command->AppendSwitch("force-dark-mode");
    command->AppendSwitch("disable-background-networking");
    command->AppendSwitch("disable-component-update");
    command->AppendSwitch("disable-sync");
    command->AppendSwitch("disable-extensions");
    command->AppendSwitch("disable-default-apps");
    command->AppendSwitch("no-first-run");
    command->AppendSwitch("no-proxy-server");
    const char* always_software = std::getenv("LIBGL_ALWAYS_SOFTWARE");
    const bool software =
        std::getenv("DESEGNOS_CEF_SOFTWARE") ||
        (always_software && std::strcmp(always_software, "1") == 0);
#if defined(__linux__)
    // Native Wayland and X11 share the same OSR path. Default ANGLE/GLX tries
    // to open X even with Ozone headless, so use ANGLE Vulkan for hardware.
    command->AppendSwitchWithValue("ozone-platform", "headless");
    // Canvas state is private and ephemeral; never open a desktop keyring
    // prompt.
    command->AppendSwitchWithValue("password-store", "basic");
    if (!software) {
      command->AppendSwitchWithValue("use-gl", "angle");
      command->AppendSwitchWithValue("use-angle", "vulkan");
    }
#endif
    if (software)
      command->AppendSwitch("disable-gpu");
  }

  CefRefPtr<CefRenderProcessHandler> GetRenderProcessHandler() override {
    return this;
  }

  void OnContextCreated(CefRefPtr<CefBrowser>,
                        CefRefPtr<CefFrame> frame,
                        CefRefPtr<CefV8Context> context) override {
    if (!frame->IsMain() || frame->GetURL() != kEditorUrl)
      return;
    auto ipc = CefV8Value::CreateObject(nullptr, nullptr);
    ipc->SetValue("postMessage",
                  CefV8Value::CreateFunction("postMessage", new Bridge),
                  V8_PROPERTY_ATTRIBUTE_READONLY);
    context->GetGlobal()->SetValue(
        "ipc", ipc,
        static_cast<cef_v8_propertyattribute_t>(
            V8_PROPERTY_ATTRIBUTE_READONLY | V8_PROPERTY_ATTRIBUTE_DONTDELETE));
  }

 private:
  bool initial_dark_ = false;
  IMPLEMENT_REFCOUNTING(App);
};

// Keep a tiny strip outside the artwork in the browser surface. A frame can
// have the new size but still contain the old DOM placement. The strip proves
// the renderer actually composited the new placement and is never sent to GPUI.
constexpr int kViewportFenceDip = 8;
constexpr char kViewportMarker[] = "__desegnos_viewport_marker__";

struct View {
  int width;
  int height;
  float scale;

  int PaintWidth() const { return static_cast<int>(std::ceil(width * scale)); }
  int PaintHeight() const { return static_cast<int>(std::ceil(height * scale)); }
  int BrowserHeight() const { return height + kViewportFenceDip; }
  int PixelBrowserHeight() const {
    return static_cast<int>(std::ceil(BrowserHeight() * scale));
  }
};

bool ReadView(const Dict& command, View& view) {
  const int width = command->GetInt("width");
  const int height = command->GetInt("height");
  const double scale = command->GetType("scale") == VTYPE_INT
                           ? command->GetInt("scale")
                           : command->GetDouble("scale");
  if (width < 1 || height < 1 || width > kMaxView ||
      height > kMaxView - kViewportFenceDip || !std::isfinite(scale) ||
      scale < 0.25 || scale > 8) {
    return false;
  }
  const View next{width, height, static_cast<float>(scale)};
  if (next.PaintWidth() > kMaxView || next.PixelBrowserHeight() > kMaxView ||
      static_cast<size_t>(next.PaintWidth()) * next.PixelBrowserHeight() * 4 >
          kMaxPaintBytes) {
    return false;
  }
  view = next;
  return true;
}

uint32_t ViewportColor(int generation) {
  // RGB is lossless in Chromium's software BGRA surface; reverse the byte
  // order when checking the paint. Include a nontrivial marker for early IDs.
  return (static_cast<uint32_t>(generation) ^ 0xa563c9u) & 0xffffffu;
}

class Client final : public CefClient,
                     public CefLifeSpanHandler,
                     public CefRenderHandler,
                     public CefRequestHandler,
                     public CefLoadHandler,
                     public CefDevToolsMessageObserver {
 public:
  Client(std::shared_ptr<Mount> mount, Wire* wire, View view, bool dark,
         bool active)
      : mount_(std::move(mount)), wire_(wire), view_(view), dark_(dark),
        active_(active) {}

  CefRefPtr<CefLifeSpanHandler> GetLifeSpanHandler() override { return this; }
  CefRefPtr<CefRenderHandler> GetRenderHandler() override { return this; }
  CefRefPtr<CefRequestHandler> GetRequestHandler() override { return this; }
  CefRefPtr<CefLoadHandler> GetLoadHandler() override { return this; }

  void OnAfterCreated(CefRefPtr<CefBrowser> browser) override {
    browser_ = browser;
    dev_tools_registration_ =
        browser_->GetHost()->AddDevToolsMessageObserver(this);
    ApplyAppearance();
    if (!active_)
      ApplyActivation();
    wire_->Send("ready");
  }

  void OnBeforeClose(CefRefPtr<CefBrowser>) override {
    dev_tools_registration_ = nullptr;
    browser_ = nullptr;
    CefQuitMessageLoop();
  }

  void OnDevToolsMethodResult(CefRefPtr<CefBrowser>,
                              int message_id,
                              bool success,
                              const void* result,
                              size_t size) override {
    if (!success && result) {
      std::fprintf(stderr, "CEF canvas DevTools command failed: %.*s\n",
                   static_cast<int>(std::min<size_t>(size, 4096)),
                   static_cast<const char*>(result));
    }
    if (message_id == resume_method_) {
      resume_method_ = 0;
      if (active_ && browser_)
        SetAnimationRate(1.0);
    }
  }

  bool OnBeforePopup(CefRefPtr<CefBrowser>,
                     CefRefPtr<CefFrame>,
                     int,
                     const CefString&,
                     const CefString&,
                     cef_window_open_disposition_t,
                     bool,
                     const CefPopupFeatures&,
                     CefWindowInfo&,
                     CefRefPtr<CefClient>&,
                     CefBrowserSettings&,
                     Dict&,
                     bool*) override {
    return true;
  }

  bool OnBeforeBrowse(CefRefPtr<CefBrowser>,
                      CefRefPtr<CefFrame> frame,
                      CefRefPtr<CefRequest> request,
                      bool,
                      bool) override {
    if (frame->IsMain())
      return request->GetURL() != kEditorUrl &&
             request->GetURL() != "about:blank";
    return EditorPath(request->GetURL()).empty() &&
           request->GetURL() != "about:blank";
  }

  CefRefPtr<CefResourceRequestHandler> GetResourceRequestHandler(
      CefRefPtr<CefBrowser>,
      CefRefPtr<CefFrame>,
      CefRefPtr<CefRequest> request,
      bool,
      bool,
      const CefString&,
      bool& disable_default) override {
    const auto url = request->GetURL().ToString();
    disable_default = EditorPath(url).empty() && !url.starts_with("data:") &&
                      !url.starts_with("blob:") && url != "about:blank";
    return nullptr;
  }

  void OnRenderProcessTerminated(CefRefPtr<CefBrowser>,
                                 TerminationStatus status,
                                 int error_code,
                                 const CefString& message) override {
    const auto report = "CEF renderer terminated (status " +
                        std::to_string(status) + ", code " +
                        std::to_string(error_code) + "): " + message.ToString();
    std::fprintf(stderr, "%s\n", report.c_str());
    wire_->Send("error", report);
  }

  void OnLoadStart(CefRefPtr<CefBrowser>,
                   CefRefPtr<CefFrame>,
                   TransitionType) override {
    // New documents (including the artwork iframe) have their own timeline.
    if (!active_)
      SetAnimationRate(0.0);
  }

  void OnLoadError(CefRefPtr<CefBrowser>,
                   CefRefPtr<CefFrame> frame,
                   ErrorCode code,
                   const CefString& message,
                   const CefString&) override {
    if (frame->IsMain() && code != ERR_ABORTED) {
      wire_->Send("error",
                  "CEF editor page load failed: " + message.ToString());
    }
  }

  bool OnProcessMessageReceived(CefRefPtr<CefBrowser>,
                                CefRefPtr<CefFrame> frame,
                                CefProcessId source,
                                CefRefPtr<CefProcessMessage> msg) override {
    if (source != PID_RENDERER || msg->GetName() != kBridge ||
        !frame->IsMain() || frame->GetURL() != kEditorUrl)
      return false;
    const auto arguments = msg->GetArgumentList();
    if (arguments->GetSize() == 1 && arguments->GetType(0) == VTYPE_STRING) {
      const auto message = arguments->GetString(0).ToString();
      if (!message.empty() && message.size() <= 65536)
        wire_->Send("ipc", message);
    }
    return true;
  }

  void GetViewRect(CefRefPtr<CefBrowser>, CefRect& rect) override {
    rect = CefRect(0, 0, view_.width, view_.BrowserHeight());
  }

  bool GetScreenInfo(CefRefPtr<CefBrowser>, CefScreenInfo& info) override {
    info.device_scale_factor = view_.scale;
    info.depth = 32;
    info.depth_per_component = 8;
    info.rect = CefRect(0, 0, view_.width, view_.BrowserHeight());
    info.available_rect = info.rect;
    return true;
  }

  void OnPaint(CefRefPtr<CefBrowser>,
               PaintElementType type,
               const RectList& dirty,
               const void* buffer,
               int width,
               int height) override {
    if (!active_)
      return;
    if (!loaded_ || type != PET_VIEW || width != view_.PaintWidth() ||
        height != view_.PixelBrowserHeight()) {
      return;
    }
    const int artwork_height = view_.PaintHeight();
    if (view_generation_) {
      const int fence_row = artwork_height + (height - artwork_height - 1) / 2;
      const auto* pixel = static_cast<const uint8_t*>(buffer) +
          (static_cast<size_t>(fence_row) * width + width / 2) * 4;
      const uint32_t ink = (pixel[2] << 16) | (pixel[1] << 8) | pixel[0];
      if (ink != ViewportColor(view_generation_) || pixel[3] != 255)
        return;
    }
    RectList artwork_dirty;
    for (auto rect : dirty) {
      if (rect.y >= artwork_height)
        continue;
      rect.height = std::min(rect.height, artwork_height - rect.y);
      if (rect.height > 0)
        artwork_dirty.push_back(rect);
    }
    wire_->Paint(width, artwork_height, view_generation_, artwork_dirty, buffer);
  }

  void Execute(const Dict& command) {
    if (!browser_)
      return;
    const auto cmd = Get(command, "cmd");
    auto host = browser_->GetHost();
    if (cmd == "close") {
      host->CloseBrowser(true);
    } else if (cmd == "files") {
      if (!mount_->Replace(command->GetDictionary("files"))) {
        wire_->Send("error", "Invalid CEF canvas file manifest");
      }
    } else if (cmd == "load") {
      if (Get(command, "url") == kEditorUrl) {
        loaded_ = true;
        browser_->GetMainFrame()->LoadURL(kEditorUrl);
      }
    } else if (cmd == "script") {
      auto frame = browser_->GetMainFrame();
      if (frame && frame->GetURL() == kEditorUrl) {
        frame->ExecuteJavaScript(Get(command, "source"), kEditorUrl, 0);
      }
    } else if (cmd == "viewport") {
      View next{};
      auto placement = command->GetList("placement");
      const int generation = command->GetInt("generation");
      auto frame = browser_->GetMainFrame();
      if (!ReadView(command, next) || !placement || placement->GetSize() != 5 ||
          generation <= 0 || !frame || frame->GetURL() != kEditorUrl) {
        wire_->Send("error", "Invalid CEF canvas viewport");
        return;
      }
      auto args = CefValue::Create();
      args->SetList(placement);
      const auto color = ViewportColor(generation);
      const auto ink = "rgb(" + std::to_string(color >> 16) + "," +
          std::to_string((color >> 8) & 255) + "," +
          std::to_string(color & 255) + ")";
      // Both DOM mutations run in one task in the trusted top frame. Whatever
      // order Chromium applies the resize and this task, only matching paints
      // leave the worker.
      frame->ExecuteJavaScript(
          "window.placeCanvas(..." + CefWriteJSON(args, JSON_WRITER_DEFAULT).ToString() +
          ");(()=>{let e=document.getElementById('" + kViewportMarker +
          "');if(!e){e=document.createElement('div');e.id='" + kViewportMarker +
          "';document.body.append(e);}"
          "e.style.cssText='position:fixed;inset:auto 0 0 0;height:" +
          std::to_string(kViewportFenceDip) +
          "px;background:" + ink +
          ";pointer-events:none;z-index:2147483647'})()", kEditorUrl, 0);
      view_generation_ = generation;
      ApplyView(next);
      host->Invalidate(PET_VIEW);
    } else if (cmd == "appearance") {
      dark_ = command->GetBool("dark");
      ApplyAppearance();
    } else if (cmd == "activation") {
      const bool active = command->GetBool("active");
      if (active_ != active) {
        active_ = active;
        ApplyActivation();
      }
    } else if (cmd == "focus") {
      host->SetFocus(command->GetBool("focused"));
    } else if (cmd == "capture-lost") {
      host->SendCaptureLostEvent();
    } else if (cmd == "key") {
      const auto kind = Get(command, "kind");
      CefKeyEvent key;
      if (kind == "down")
        key.type = KEYEVENT_RAWKEYDOWN;
      else if (kind == "up")
        key.type = KEYEVENT_KEYUP;
      else if (kind == "char")
        key.type = KEYEVENT_CHAR;
      else
        return;
      key.windows_key_code = command->GetInt("code");
      key.native_key_code = command->GetInt("native");
      key.character = static_cast<char16_t>(command->GetInt("character"));
      key.unmodified_character = key.character;
      key.modifiers = command->GetInt("modifiers");
      host->SendKeyEvent(key);
    } else if (cmd == "move" || cmd == "button" || cmd == "wheel") {
      CefMouseEvent mouse;
      mouse.x = command->GetInt("x");
      mouse.y = command->GetInt("y");
      mouse.modifiers = command->GetInt("modifiers");
      if (cmd == "move") {
        host->SendMouseMoveEvent(mouse, command->GetBool("leave"));
      } else if (cmd == "wheel") {
        host->SendMouseWheelEvent(mouse, command->GetInt("dx"),
                                  command->GetInt("dy"));
      } else {
        const auto button = Get(command, "button");
        auto type = MBT_LEFT;
        if (button == "right")
          type = MBT_RIGHT;
        else if (button == "middle")
          type = MBT_MIDDLE;
        host->SendMouseClickEvent(mouse, type, command->GetBool("up"),
                                  std::clamp(command->GetInt("count"), 1, 3));
      }
    }
  }

 private:
  void ApplyView(View next) {
    const auto before = view_;
    view_ = next;
    auto host = browser_->GetHost();
    if (before.scale != next.scale)
      host->NotifyScreenInfoChanged();
    if (before.width != next.width || before.height != next.height ||
        before.scale != next.scale) {
      host->WasResized();
    }
  }

  void SetAnimationRate(double rate) {
    auto params = CefDictionaryValue::Create();
    params->SetDouble("playbackRate", rate);
    browser_->GetHost()->ExecuteDevToolsMethod(
        0, "Animation.setPlaybackRate", params);
  }

  void ApplyActivation() {
    // Keep the last GPUI texture while Chromium stops painting and running
    // requestAnimationFrame. Pause the document timelines as well.
    auto host = browser_->GetHost();
    if (!active_) {
      resume_method_ = 0;
      SetAnimationRate(0.0);
      host->WasHidden(true);
      return;
    }

    host->WasHidden(false);
    host->Invalidate(PET_VIEW);
    // Invalidate can paint cached content before the renderer's clock ticks.
    // Resume on a real animation frame so hidden time isn't added to playback.
    auto params = CefDictionaryValue::Create();
    params->SetString("expression",
                      "new Promise(resolve => requestAnimationFrame(() => resolve()))");
    params->SetBool("awaitPromise", true);
    resume_method_ = host->ExecuteDevToolsMethod(0, "Runtime.evaluate", params);
    if (!resume_method_)
      SetAnimationRate(1.0);
  }

  void ApplyAppearance() {
    auto host = browser_->GetHost();
    host->GetRequestContext()->SetChromeColorScheme(
        dark_ ? CEF_COLOR_VARIANT_DARK : CEF_COLOR_VARIANT_LIGHT, 0);
    auto feature = CefDictionaryValue::Create();
    feature->SetString("name", "prefers-color-scheme");
    feature->SetString("value", dark_ ? "dark" : "light");
    auto features = CefListValue::Create();
    features->SetDictionary(0, feature);
    auto params = CefDictionaryValue::Create();
    params->SetList("features", features);
    host->ExecuteDevToolsMethod(0, "Emulation.setEmulatedMedia", params);
  }

  const std::shared_ptr<Mount> mount_;
  Wire* const wire_;
  View view_;
  int view_generation_ = 0;
  bool dark_;
  bool active_;
  int resume_method_ = 0;
  bool loaded_ = false;
  CefRefPtr<CefBrowser> browser_;
  CefRefPtr<CefRegistration> dev_tools_registration_;
  IMPLEMENT_REFCOUNTING(Client);
};

class CommandTask final : public CefTask {
 public:
  CommandTask(CefRefPtr<Client> client, Dict command)
      : client_(std::move(client)), command_(std::move(command)) {}
  void Execute() override { client_->Execute(command_); }

 private:
  const CefRefPtr<Client> client_;
  const Dict command_;
  IMPLEMENT_REFCOUNTING(CommandTask);
};

Dict ReadCommand(bool& eof) {
  std::string line;
  for (int ch; (ch = std::getc(stdin)) != EOF;) {
    if (ch == '\n')
      return Parse(line);
    if (line.size() >= kMaxCommand) {
      eof = true;
      return nullptr;
    }
    line.push_back(static_cast<char>(ch));
  }
  eof = true;
  return nullptr;
}

#ifdef __linux__
// Keep the browser's ordinary stack protection even with CEF's release LTO.
[[gnu::noinline]]
#endif
int RunBrowser(const CefMainArgs& args, CefRefPtr<App> app, void* sandbox) {
#ifndef _WIN32
  std::signal(SIGPIPE, SIG_IGN);
#endif
  FILE* output = ProtocolOutput();
  if (!output)
    return 1;
  Wire wire(output);
  bool eof = false;
  auto init = ReadCommand(eof);
  View view{};
  if (!init || Get(init, "cmd") != "init" || !ReadView(init, view)) {
    wire.Send("error",
              "First CEF canvas command must configure a valid viewport");
    return 1;
  }

  const std::string csp = Get(init, "csp");
  const auto supplied_root = fs::u8path(Get(init, "root"));
  std::error_code error;
  const auto root = fs::canonical(supplied_root, error);
  if (!supplied_root.is_absolute() || error || !fs::is_directory(root, error) ||
      error || csp.empty() || csp.size() > 4096 ||
      csp.find_first_of("\r\n") != std::string::npos) {
    wire.Send("error", "Invalid private CEF canvas root or CSP");
    return 1;
  }
  const auto profile = root / ".cef-profile";
  if (!fs::create_directory(profile, error) || error) {
    wire.Send("error", "Could not create the private CEF canvas profile");
    return 1;
  }

  app->SetInitialDark(init->GetBool("dark"));
  CefSettings settings;
  settings.windowless_rendering_enabled = true;
  settings.command_line_args_disabled = true;
  settings.log_severity = LOGSEVERITY_DISABLE;
  const auto utf8_profile = profile.u8string();
  CefString(&settings.root_cache_path) =
      std::string(utf8_profile.begin(), utf8_profile.end());
  if (!CefInitialize(args, settings, app, sandbox)) {
    wire.Send("error",
              "CEF initialization failed: " + std::to_string(CefGetExitCode()));
    return 1;
  }

  auto mount = std::make_shared<Mount>(root, csp);
  CefRequestContextSettings context_settings;
  context_settings.cookieable_schemes_exclude_defaults = true;
  auto context = CefRequestContext::CreateContext(context_settings, nullptr);
  context->SetChromeColorScheme(
      init->GetBool("dark") ? CEF_COLOR_VARIANT_DARK : CEF_COLOR_VARIANT_LIGHT,
      0);
  context->RegisterSchemeHandlerFactory(kScheme, kHost, new Factory(mount));
  auto client = CefRefPtr<Client>(new Client(
      mount, &wire, view, init->GetBool("dark"), init->GetBool("active")));

  CefWindowInfo window;
  window.SetAsWindowless(kNullWindowHandle);
  CefBrowserSettings browser_settings;
  browser_settings.windowless_frame_rate = 120;
  CefRefPtr<CefBrowser> browser = CefBrowserHost::CreateBrowserSync(
      window, client, "about:blank", browser_settings, nullptr, context);
  if (!browser) {
    wire.Send("error", "Could not create CEF windowless browser");
    client = nullptr;
    context = nullptr;
    CefShutdown();
    return 1;
  }
  browser = nullptr;
  context = nullptr;

  std::thread commands([client, &wire] {
    bool eof = false;
    while (!eof) {
      auto command = ReadCommand(eof);
      if (!command) {
        if (!eof)
          wire.Send("error", "Invalid CEF canvas command JSON");
        continue;
      }
      if (Get(command, "cmd") == "close")
        break;
      CefPostTask(TID_UI, new CommandTask(client, command));
    }
    auto close = CefDictionaryValue::Create();
    close->SetString("cmd", "close");
    CefPostTask(TID_UI, new CommandTask(client, close));
  });
  CefRunMessageLoop();
  commands.join();
  client = nullptr;
  CefShutdown();
  return 0;
}

// Chromium changes the stack canary in forked Linux zygote children. Only
// these entry frames can outlive that change (CEF annotates its own frames).
#ifdef __linux__
NO_STACK_PROTECTOR
#endif
[[maybe_unused]] int Run(const CefMainArgs& args, void* sandbox = nullptr) {
  auto app = CefRefPtr<App>(new App);
  const int subprocess = CefExecuteProcess(args, app, sandbox);
  if (subprocess >= 0)
    return subprocess;
  return RunBrowser(args, std::move(app), sandbox);
}
}  // namespace

#ifdef _WIN32
CEF_BOOTSTRAP_EXPORT int RunWinMain(HINSTANCE instance,
                                    LPWSTR,
                                    int,
                                    void* sandbox,
                                    cef_version_info_t*) {
  if (!sandbox)
    return 1;
  return Run(CefMainArgs(instance), sandbox);
}
#elif defined(__APPLE__)
int main(int argc, char** argv) {
  CefScopedLibraryLoader library;
#ifdef DESEGNOS_CEF_HELPER
  CefScopedSandboxContext sandbox;
  if (!sandbox.Initialize(argc, argv) || !library.LoadInHelper())
    return 1;
  return CefExecuteProcess(CefMainArgs(argc, argv), new App, nullptr);
#else
  if (!library.LoadInMain())
    return 1;
  @autoreleasepool {
    [DesegnosCanvasApplication sharedApplication];
    return Run(CefMainArgs(argc, argv));
  }
#endif
}
#else
NO_STACK_PROTECTOR
int main(int argc, char** argv) {
  return Run(CefMainArgs(argc, argv));
}
#endif
