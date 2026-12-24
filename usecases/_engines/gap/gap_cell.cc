// One GAP kernel as a measured cell: read a serialized graph, run the kernel,
// time the call, write the raw answer to a file and the times to stdout as JSON.
//
// The kernel is GAP's own source file, included unmodified (KERNEL_FILE, set by
// build.sh); only its main() is renamed out of the way. One binary per kernel:
// GAP's files define clashing names.
//
//   gap_cell_pr GRAPH OUT SOURCE DELTA MAX_ITER TOL WARM_LIMIT_S

#include <algorithm>
#include <cinttypes>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <iostream>
#include <limits>
#include <queue>
#include <random>
#include <string>
#include <vector>

#define main gap_main
#include KERNEL_FILE
#undef main

#include "reader.h"

#ifdef KERNEL_sssp
typedef WGraph GraphT;
typedef Reader<NodeID, WNode, WeightT, true> ReaderT;
#else
typedef Graph GraphT;
typedef Reader<NodeID, NodeID, WeightT, true> ReaderT;
#endif

int main(int argc, char* argv[]) {
  if (argc != 8) {
    std::cerr << "usage: gap_cell GRAPH OUT SOURCE DELTA MAX_ITER TOL WARM_LIMIT_S" << std::endl;
    return 2;
  }
  const NodeID source = std::atoi(argv[3]);
  const WeightT delta = std::atoi(argv[4]);
  const int max_iter = std::atoi(argv[5]);
  const double tol = std::atof(argv[6]);
  const double warm_limit = std::atof(argv[7]);
  (void)source; (void)delta; (void)max_iter; (void)tol;

  Timer t;
  t.Start();
  ReaderT reader(argv[1]);
  GraphT g = reader.ReadSerializedGraph();
  t.Stop();
  const double read_s = t.Seconds();

  double seconds[2] = {0, -1};
  for (int run = 0; run < 2; run++) {
    if (run == 1 && seconds[0] >= warm_limit) break;
    t.Start();
#if defined(KERNEL_pr)
    auto ans = PageRankPullGS(g, max_iter, tol);
#elif defined(KERNEL_cc)
    auto ans = Afforest(g);
#elif defined(KERNEL_bfs)
    auto ans = DOBFS(g, source);
#elif defined(KERNEL_sssp)
    auto ans = DeltaStep(g, source, delta);
#elif defined(KERNEL_tc)
    int64_t ans = Hybrid(g);
#endif
    t.Stop();
    seconds[run] = t.Seconds();
    if (run == 0) {
      std::ofstream out(argv[2], std::ios::binary);
#if defined(KERNEL_tc)
      out.write(reinterpret_cast<const char*>(&ans), sizeof(ans));
#else
      out.write(reinterpret_cast<const char*>(ans.data()), ans.size() * sizeof(*ans.data()));
#endif
      if (!out) {
        std::cerr << "cannot write " << argv[2] << std::endl;
        return 3;
      }
    }
  }
  // GAP prints its own lines to stdout; the caller reads the last one.
  std::printf("{\"read_s\": %.6f, \"kernel_s\": %.6f, \"warm_s\": ", read_s, seconds[0]);
  if (seconds[1] < 0)
    std::printf("null}\n");
  else
    std::printf("%.6f}\n", seconds[1]);
  return 0;
}
