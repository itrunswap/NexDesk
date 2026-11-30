#!/bin/bash
# Collect only NexDesk and its receiver. Uses the built-in tools on macOS.
set -u
export LC_ALL=C
report="${1:-$HOME/Desktop/NexDesk-memory-$(date +%Y%m%d-%H%M%S).csv}"
seconds="${2:-180}"
case "$seconds" in ''|*[!0-9]*) echo "Duration must be a whole number of seconds."; exit 2;; esac
if [[ -e "$report" ]]; then echo "File already exists: $report"; exit 2; fi
printf '%s\n' 'time,process_count,top_memory_MiB,cpu_percent_one_core' > "$report" || exit 1
echo "将记录 NexDesk $seconds 秒。可依次打开软件、连接、滚动、断开。结果保存在 $report"
start=$SECONDS
while (( SECONDS-start < seconds )); do
  ids=()
  while IFS= read -r main; do
    [[ "$main" =~ ^[0-9]+$ ]] || continue
    ids+=( "$main" )
    while IFS= read -r agent; do
      [[ "$agent" =~ ^[0-9]+$ ]] && ids+=( "$agent" )
    done < <(/usr/bin/pgrep -P "$main" -x nexdesk-agent || true)
  done < <(/usr/bin/pgrep -x NexDesk || true)
  if (( ${#ids[@]} == 0 )); then
    printf '%s,0,0,0\n' "$(date '+%F %T')" >> "$report"
    sleep 1
    continue
  fi
  args=()
  for p in "${ids[@]}"; do args+=( -pid "$p" ); done
  tmp=$(/usr/bin/top -l 2 -s 1 -stats pid,mem,cpu "${args[@]}" 2>/dev/null) || continue
  row=$(echo "$tmp" | awk '
    function mib(v, unit) {
      gsub(/[+-]$/, "", v); unit=substr(v,length(v),1);
      if (unit=="G") return (v+0)*1024;
      if (unit=="M") return v+0;
      if (unit=="K") return (v+0)/1024;
      return (v+0)/1048576;
    }
    $1=="PID" { delete mem; delete cpu }
    $1~/^[0-9]+$/ && $2~/[BKMG][+-]?$/ { mem[$1]=mib($2); cpu[$1]=$3+0 }
    END { for(id in mem){n++;m+=mem[id];c+=cpu[id]} printf "%d,%.1f,%.1f",n,m,c }')
  printf '%s,%s\n' "$(date '+%F %T')" "$row" >> "$report"
done
echo "采样已保存到 $report"
