// Moves the wall clock of a program, so that the server writes the same times in every run. Loaded
// with `LD_PRELOAD`; data.mjs builds it. The file `LOOKS_CLOCK` names holds two numbers: seconds to
// add to the real clock, and, if not zero, the second at which the clock stands still instead. The
// monotonic clock, which everything that waits uses, stays as it is.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

static const volatile int64_t *file_numbers(void) {
  static const volatile int64_t *shared;
  if (!shared) {
    const char *path = getenv("LOOKS_CLOCK");
    int file = path ? open(path, O_RDONLY | O_CLOEXEC) : -1;
    if (file < 0) return NULL;
    void *map = mmap(NULL, 2 * sizeof(int64_t), PROT_READ, MAP_SHARED, file, 0);
    close(file);
    if (map == MAP_FAILED) return NULL;
    shared = map;
  }
  return shared;
}

static void move(time_t *seconds, long *fraction) {
  const volatile int64_t *numbers = file_numbers();
  if (!numbers) return;
  if (numbers[1]) {
    *seconds = numbers[1];
    *fraction = 0;
  } else {
    *seconds += numbers[0];
  }
}

int clock_gettime(clockid_t id, struct timespec *time) {
  static int (*real)(clockid_t, struct timespec *);
  if (!real) real = dlsym(RTLD_NEXT, "clock_gettime");
  int result = real(id, time);
  if (result == 0 && (id == CLOCK_REALTIME || id == CLOCK_REALTIME_COARSE)) move(&time->tv_sec, &time->tv_nsec);
  return result;
}

int gettimeofday(struct timeval *restrict time, void *restrict zone) {
  static int (*real)(struct timeval *restrict, void *restrict);
  if (!real) real = dlsym(RTLD_NEXT, "gettimeofday");
  int result = real(time, zone);
  if (result == 0 && time) move(&time->tv_sec, &time->tv_usec);
  return result;
}

time_t time(time_t *out) {
  struct timespec now;
  clock_gettime(CLOCK_REALTIME, &now);
  if (out) *out = now.tv_sec;
  return now.tv_sec;
}
