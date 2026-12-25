/* The Linux server promises glibc 2.34 and is linked on a machine with 2.35, which has hypot and hypotf in a second
   version. A program linked there asks for that one and does not start with an older glibc. The first version is in
   every glibc: scripts/package.sh links this file and has the linker send both names here (--wrap). When a function
   of a still newer glibc comes in, release.yml ("The oldest glibc it runs with") stops; add it here. */
#if defined(__x86_64__)
#define FIRST "GLIBC_2.2.5"
#elif defined(__aarch64__)
#define FIRST "GLIBC_2.17"
#else
#error "the first glibc of this processor"
#endif

double first_hypot(double, double);
float first_hypotf(float, float);
__asm__(".symver first_hypot, hypot@" FIRST);
__asm__(".symver first_hypotf, hypotf@" FIRST);

double __wrap_hypot(double x, double y) { return first_hypot(x, y); }
float __wrap_hypotf(float x, float y) { return first_hypotf(x, y); }
