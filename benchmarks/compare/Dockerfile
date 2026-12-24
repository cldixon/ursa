# The use cases' image: a released `ursa` binary, every use case with the shared
# runner, and every comparison engine of usecases/_engines/ at the versions in
# its pins.toml: igraph, rustworkx, NetworkX, NetworKit, DuckDB (with DuckPGQ, if
# its extension host answers while the image builds) and the GAP Benchmark Suite,
# built from source. For Fargate, EC2 and CI. (The Bluesky benchmark has its own
# image, ../bluesky_cloud/Dockerfile.)
#
# `bench-cloud.sh push --usecases VERSION` builds and pushes it. By hand, from the
# repository's root, as it needs both directories:
#
#   docker build --build-arg URSA_VERSION=0.16.0 -f benchmarks/compare/Dockerfile -t ursa-usecases .
#   docker run --rm ursa-usecases --usecase karate --size sample --compare
#   docker run --rm -v /work:/work --entrypoint python ursa-usecases \
#       /opt/ursa/benchmarks/compare/compare.py --graph /work/cmp/bsky-5m --out /work/cmp/out
#
# Python 3.14: the oldest with a NetworKit wheel for linux/arm64.
FROM python:3.14-slim-bookworm

# No default: most use cases need a recent release.
ARG URSA_VERSION

RUN test -n "${URSA_VERSION}" || { echo "pass --build-arg URSA_VERSION=..."; exit 1; }
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl g++ git make \
 && rm -rf /var/lib/apt/lists/*
RUN curl -fsSL https://ursagraph.dev/install.sh \
      | URSA_VERSION="${URSA_VERSION}" URSA_INSTALL_DIR=/usr/local/bin sh \
 && ursa --version

# The engines first, in layers of their own: they change less than the use cases.
COPY usecases/_engines /opt/ursa/usecases/_engines
RUN pip install --no-cache-dir $(python /opt/ursa/usecases/_engines/pins.py) boto3
ENV GAPBS_DIR=/opt/gapbs
RUN sh /opt/ursa/usecases/_engines/gap/build.sh
COPY benchmarks/compare/prep.py benchmarks/compare/cell.py benchmarks/compare/compare.py \
     /opt/ursa/benchmarks/compare/
RUN python /opt/ursa/usecases/_engines/engine_cell.py --engine duckpgq --install

COPY usecases /opt/ursa/usecases

WORKDIR /work
ENTRYPOINT ["python", "/opt/ursa/usecases/_runner/cloud.py"]
CMD ["--help"]
