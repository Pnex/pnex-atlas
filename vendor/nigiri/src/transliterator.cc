#include "nigiri/transliterator.h"

namespace nigiri {

// PNeX Atlas: no ICU, thus no name in another script than the ones of the feed.
struct transliterator::impl {};
transliterator::transliterator() = default;
transliterator::~transliterator() = default;
bool transliterator::place_international(std::vector<translation>&) {
  return false;
}

}  // namespace nigiri
