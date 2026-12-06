#!/usr/bin/env bash
# Peak memory of N functions executed at the same time -> results/memory.csv
#   Every function gets one GET /matmul/$MATMUL_N request at the same moment (about 23 MiB of data per call
#   for n = 1000). The memory is sampled during the execution and the peak is recorded.
#   A         - N containers, one per function: the sum of the containers
#   A_docker  - growth of the Docker processes (Linux only): the daemon, containerd, a shim per container
#               and a proxy per published port
#   A_total   - A + A_docker of the same run
#   C_backend - N functions in the one backend process: the peak growth of the backend container over its
#               state after a restart, done after the deploys and before the calls (so the memory left by
#               the compilation at deploy is not counted). idle_backend is that state.
#   C_stack   - the same for all containers of the platform together (backend, nginx, db, s3)
#   growth_per_function_nX_nY - (total at Y - total at X) / (Y - X) for the last two counts, per run
# The platform must be running: docker compose -f compose.prod.yml up -d --build --wait
# Usage: bash tests/memory.sh            quick check: RUNS=1 COUNTS="1 2" bash tests/memory.sh
source "$(dirname "$0")/lib.sh"
TEST=memory
RUNS=${RUNS:-5}
COUNTS=${COUNTS:-"1 10 50"}   # must be ascending
SETTLE_SECONDS=3               # pause after starting the containers or restarting the backend
SAMPLE_SECONDS=0.25            # how often the memory is read during the calls
CALL_TIMEOUT=300               # 50 calls of a few seconds each share the cores, so one call can take ~30 s
FUNCTION_MEMORY_MB=128         # memory limit of the deployed functions (a call needs ~23 MiB)
PAGE_SIZE=$(getconf PAGESIZE)
FUNCTIONS=()
CURL_ARGS=()
SAMPLER=
declare -A TOTALS              # "<variant>,<n>" -> total in MiB of the current run
WORK=$(mktemp -d)

cleanup() {
  if [[ -n $SAMPLER ]]; then kill "$SAMPLER" 2>/dev/null || true; fi
  remove_containers $(docker ps -aq --filter name=memory-a-)
  for id in "${FUNCTIONS[@]}"; do platform_delete "$id"; done
  rm -rf "$WORK"
}

# ---------- memory readings (in bytes, integers) ----------

# Memory of a container as `docker stats` shows it (usage without the inactive page cache).
# Read straight from the cgroup (v2), because asking the Docker API about 50 containers takes seconds;
# falls back to the Docker API where the cgroup is not visible (e.g. Docker Desktop on macOS).
container_memory_bytes() {
  local id=$1 dir key value inactive=0
  for dir in "/sys/fs/cgroup/system.slice/docker-$id.scope" "/sys/fs/cgroup/docker/$id"; do
    if [[ -r $dir/memory.current ]]; then
      while read -r key value; do
        if [[ $key == inactive_file ]]; then
          inactive=$value
          break
        fi
      done <"$dir/memory.stat"
      echo $(($(<"$dir/memory.current") - inactive))
      return
    fi
  done
  curl -s --unix-socket "$DOCKER_SOCKET" "http://localhost/containers/$id/stats?stream=false&one-shot=true" |
    jq -r '.memory_stats.usage - (.memory_stats.stats.inactive_file // 0)'
}

# sum_memory <container id>...: the memory of the containers together
sum_memory() {
  local id total=0
  for id in "$@"; do
    total=$((total + $(container_memory_bytes "$id")))
  done
  echo "$total"
}

# Resident memory of the Docker processes (same processes as docker_overhead_usage in lib.sh); 0 outside Linux.
docker_overhead_bytes() {
  local pages=0 pid resident
  for pid in $(pgrep '^(dockerd|containerd|docker-proxy)' || true); do
    { read -r _ resident _ </proc/"$pid"/statm; } 2>/dev/null || continue
    pages=$((pages + resident))
  done
  echo $((pages * PAGE_SIZE))
}

full_id() {
  docker inspect -f '{{.Id}}' "$@"
}

mib() {
  calc "$1 / 1048576"
}

# Meters print one line of numbers per reading; the peak is taken per column.
meter_a() {
  echo "$(sum_memory "${A_IDS[@]}") $(docker_overhead_bytes)"
}
meter_c() {
  echo "$(container_memory_bytes "$BACKEND_ID") $(sum_memory "${STACK_IDS[@]}")"
}

# ---------- calls ----------

# call_all <url>...: sends one GET to every url at the same moment (with CURL_ARGS) and waits for all;
# stops the script if any answer is not 200.
call_all() {
  local i=0 url status pids=()
  for url in "$@"; do
    curl -s -o /dev/null -m "$CALL_TIMEOUT" -w '%{http_code}' "${CURL_ARGS[@]}" "$url" >"$WORK/status-$i" &
    pids+=($!)
    ((++i))
  done
  wait "${pids[@]}" || true   # a failed curl leaves "000" in its status file, checked below
  i=0
  for url in "$@"; do
    status=$(<"$WORK/status-$i")
    [[ $status == 200 ]] || die "call to $url answered $status"
    ((++i))
  done
}

# measure_peak <meter> <url>...: calls the urls at the same moment while reading the meter every
# SAMPLE_SECONDS; writes the highest value of every column to $WORK/peak.
measure_peak() {
  local meter=$1
  shift
  : >"$WORK/samples"
  (while true; do
    "$meter" >>"$WORK/samples"
    sleep "$SAMPLE_SECONDS"
  done) &
  SAMPLER=$!
  call_all "$@"
  kill "$SAMPLER" 2>/dev/null || true
  wait "$SAMPLER" 2>/dev/null || true
  SAMPLER=
  "$meter" >>"$WORK/samples"   # one more reading, in case the calls ended before the first one
  awk '{ for (i = 1; i <= NF; i++) if (NR == 1 || $i > max[i]) max[i] = $i }
       END { for (i = 1; i <= NF; i++) printf "%.0f%s", max[i], (i < NF ? " " : "\n") }' \
    "$WORK/samples" >"$WORK/peak"
}

# ---------- results ----------

# record_total <variant> <run> <n> <MiB>: the total and the share of one function
record_total() {
  TOTALS["$1,$3"]=$4
  record "$1" "$2" "total_n$3" "$4" MiB
  record "$1" "$2" "per_function_n$3" "$(calc "$4 / $3")" MiB
}

# record_growth <run>: memory added by one more function between the last two counts (the last table row)
record_growth() {
  local run=$1 counts variant from to
  read -r -a counts <<<"$COUNTS"
  ((${#counts[@]} >= 2)) || return 0
  from=${counts[-2]}
  to=${counts[-1]}
  for variant in A A_docker A_total C_backend C_stack; do
    record "$variant" "$run" "growth_per_function_n${from}_n${to}" \
      "$(calc "(${TOTALS["$variant,$to"]} - ${TOTALS["$variant,$from"]}) / ($to - $from)")" MiB
  done
}

# ---------- variants ----------

# Variant A: n containers, each gets one /matmul request at the same moment.
measure_containers() {
  local run=$1 n=$2 i docker_before containers docker urls=()
  docker_before=$(docker_overhead_bytes)
  for i in $(seq 1 "$n"); do
    start_container "memory-a-$i" "$IMAGE_A" $((19000 + i))
    wait_until_ok "http://127.0.0.1:$((19000 + i))/hello"
    urls+=("http://127.0.0.1:$((19000 + i))/matmul/$MATMUL_N")
  done
  mapfile -t A_IDS < <(docker ps -q --no-trunc --filter name=memory-a-)
  ((${#A_IDS[@]} == n)) || die "expected $n containers, found ${#A_IDS[@]}"
  sleep "$SETTLE_SECONDS"

  CURL_ARGS=()
  measure_peak meter_a "${urls[@]}"
  read -r containers docker <"$WORK/peak"

  record_total A "$run" "$n" "$(mib "$containers")"
  record_total A_docker "$run" "$n" "$(mib $((docker - docker_before)))"
  record_total A_total "$run" "$n" "$(mib $((containers + docker - docker_before)))"
  remove_containers $(docker ps -aq --filter name=memory-a-)
}

# Variant C: functions are deployed up to n, the backend is restarted, then each function gets one
# /matmul request at the same moment; the peak growth over the state after the restart is measured.
measure_platform() {
  local run=$1 deployed=0 n id before_backend before_stack backend stack urls
  BACKEND_ID=$(full_id "$(service_container backend)")
  mapfile -t STACK_IDS < <(full_id $($COMPOSE ps -q))

  for n in $COUNTS; do
    while ((deployed < n)); do
      platform_deploy "memory-$deployed" "$HELLO_WASM" "$FUNCTION_MEMORY_MB" "$CALL_TIMEOUT"
      FUNCTIONS+=("$FUNCTION_ID")
      ((++deployed))
    done

    restart_backend
    sleep "$SETTLE_SECONDS"
    read -r before_backend before_stack < <(meter_c)
    if [[ $n == "${COUNTS%% *}" ]]; then
      record C_backend "$run" idle_backend "$(mib "$before_backend")" MiB
    fi

    urls=()
    for id in "${FUNCTIONS[@]}"; do
      urls+=("$BASE/execute/$id/matmul/$MATMUL_N")
    done
    CURL_ARGS=(-H "Authorization: Bearer $API_KEY")
    measure_peak meter_c "${urls[@]}"
    read -r backend stack <"$WORK/peak"

    record_total C_backend "$run" "$n" "$(mib $((backend - before_backend)))"
    record_total C_stack "$run" "$n" "$(mib $((stack - before_stack)))"
  done

  for id in "${FUNCTIONS[@]}"; do platform_delete "$id"; done
  FUNCTIONS=()
}

csv_init
cleanup
WORK=$(mktemp -d)   # cleanup above removed it
platform_login

for run in $(seq 1 "$RUNS"); do
  echo "run $run of $RUNS"
  for n in $COUNTS; do
    measure_containers "$run" "$n"
  done
  measure_platform "$run"
  record_growth "$run"
done
echo "results: $CSV"
