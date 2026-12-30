#pragma once

#include <initializer_list>
#include <string>
#include <utility>

// PNeX Atlas: no OpenTelemetry. The calls of nigiri do nothing.
namespace opentelemetry::trace {
struct Span {
  Span* operator->() { return this; }
  static constexpr bool IsRecording() { return false; }
  template <typename... Args>
  void SetAttribute(Args&&...) {}
  template <typename... Args>
  void SetStatus(Args&&...) {}
  void AddEvent(char const*,
                std::initializer_list<std::pair<char const*, std::string>>) {}
};
enum class StatusCode { kUnset, kOk, kError };
struct Scope {
  explicit Scope(Span&) {}
};
}  // namespace opentelemetry::trace

namespace nigiri {
struct tracer {
  tracer* operator->() { return this; }
  template <typename... Args>
  opentelemetry::trace::Span StartSpan(Args&&...) { return {}; }
};
inline tracer get_otel_tracer() { return {}; }
}  // namespace nigiri
