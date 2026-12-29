// C interface of libvroom for the crate `vroom`: one JSON problem in, one JSON answer out, as the `vroom` command.
#include <chrono>
#include <cstdlib>
#include <cstring>

#include "rapidjson/stringbuffer.h"
#include "rapidjson/writer.h"
#include "structures/vroom/input/input.h"
#include "utils/exception.h"
#include "utils/input_parser.h"
#include "utils/output_json.h"

static char* text(const rapidjson::Document& doc) {
  rapidjson::StringBuffer buffer;
  rapidjson::Writer<rapidjson::StringBuffer> writer(buffer);
  doc.Accept(writer);
  return strdup(buffer.GetString());
}

extern "C" char* atlas_vroom_solve(const char* input,
                                   unsigned exploration,
                                   unsigned threads,
                                   long long timeout_ms) {
  try {
    vroom::Input problem;
    vroom::io::parse(problem, input, false);
    vroom::Timeout timeout;
    if (timeout_ms >= 0) {
      timeout = std::chrono::milliseconds(timeout_ms);
    }
    const auto solution = problem.solve(exploration, threads, timeout);
    return text(vroom::io::to_json(solution, problem.report_distances()));
  } catch (const vroom::Exception& e) {
    return text(vroom::io::to_json(e));
  } catch (const std::exception& e) {
    return text(vroom::io::to_json(vroom::InternalException(e.what())));
  }
}

extern "C" void atlas_vroom_free(char* answer) {
  free(answer);
}
