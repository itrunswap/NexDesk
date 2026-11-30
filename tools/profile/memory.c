#include <libproc.h>
#include <sys/resource.h>
#include <stdint.h>
int profile_memory(int pid, uint64_t *out) {
    struct rusage_info_v4 info = {0};
    if (proc_pid_rusage(pid, RUSAGE_INFO_V4, (rusage_info_t *)&info)) return -1;
    out[0] = info.ri_phys_footprint;
    out[1] = info.ri_diskio_bytesread;
    out[2] = info.ri_diskio_byteswritten;
    return 0;
}
