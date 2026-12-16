#include <ruby.h>
#include <ruby/encoding.h>
_Static_assert(sizeof(VALUE) == 4, "Railwork requires 32-bit CRuby VALUE");
_Static_assert(USE_FLONUM == 0, "Railwork requires CRuby without FLONUM");
_Static_assert(RUBY_Qnil == 2 && RUBY_Qtrue == 6, "Unexpected CRuby immediate tags");
typedef VALUE railwork_value;
typedef VALUE (*railwork_method)(int argc, const VALUE *argv, VALUE self);
