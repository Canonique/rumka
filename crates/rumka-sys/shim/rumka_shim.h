// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-2-Clause

// The C side of rumka: what the Rust layer cannot do with Umka's public API alone.
//
// Umka leaves a failed operation with longjmp(), which must never jump over a
// Rust frame. Every function here that can reach Umka's error handlers sets its
// own jmp_buf first and puts the previous one back, and functions that Umka
// calls back (host functions, hooks, the module callback) raise errors only
// after the Rust code they called has returned.
//
// It also keeps the layout of Umka's internal structures (strings, arrays, maps,
// closures, types) on the C side, so that Rust never has to repeat them.

#ifndef RUMKA_SHIM_H_INCLUDED
#define RUMKA_SHIM_H_INCLUDED

#include "umka_api.h"

#if defined(__cplusplus)
extern "C" {
#endif

// The values of UmkaTypeKind, as plain integers: rumka_shim.c checks each
// against the enumeration.
#define RUMKA_KIND_NONE      0
#define RUMKA_KIND_FORWARD   1
#define RUMKA_KIND_VOID      2
#define RUMKA_KIND_NULL      3
#define RUMKA_KIND_INT8      4
#define RUMKA_KIND_INT16     5
#define RUMKA_KIND_INT32     6
#define RUMKA_KIND_INT       7
#define RUMKA_KIND_UINT8     8
#define RUMKA_KIND_UINT16    9
#define RUMKA_KIND_UINT32    10
#define RUMKA_KIND_UINT      11
#define RUMKA_KIND_BOOL      12
#define RUMKA_KIND_CHAR      13
#define RUMKA_KIND_REAL32    14
#define RUMKA_KIND_REAL      15
#define RUMKA_KIND_PTR       16
#define RUMKA_KIND_ARRAY     17
#define RUMKA_KIND_DYNARRAY  18
#define RUMKA_KIND_STR       19
#define RUMKA_KIND_MAP       20
#define RUMKA_KIND_STRUCT    21
#define RUMKA_KIND_INTERFACE 22
#define RUMKA_KIND_CLOSURE   23
#define RUMKA_KIND_FIBER     24
#define RUMKA_KIND_FN        25

// What rumka_run() and rumka_call() return.
#define RUMKA_OK        0  // The function returned.
#define RUMKA_ERROR     1  // An Umka error; umkaGetError() describes it.
#define RUMKA_DEAD      2  // The interpreter has already terminated.
#define RUMKA_IN_FIBER  3  // Refused: a fiber other than the main one is running.
#define RUMKA_NO_STACK  4  // Refused: the parameters do not fit on the stack.
#define RUMKA_EXIT      5  // The program called exit(); umkaGetError() has its code and message.

// The size of the buffer rumka_type_spelling() and rumka_regularize() fill.
#define RUMKA_NAME_SIZE 256

// One entry of the Umka call stack. The strings live as long as the interpreter.
typedef struct
{
    const char *fileName;
    const char *fnName;
    int line;
} RumkaFrame;

// A function of the host, given to Umka as the upvalue of an external function.
//
// invoke() gets the parameter slots and the type of the result. result points to
// the storage of the result for a structured type, and to a zeroed stack slot
// otherwise. It returns a non-zero value to fail the Umka program.
typedef struct
{
    int (*invoke)(void *data, Umka *umka, UmkaStackSlot *params, const UmkaType *resultType, void *result);
    void *data;
} RumkaHost;

// A hook on calls, returns and fiber switches. A non-zero value stops the program.
typedef int (*RumkaHook)(void *data, int event, const char *fileName, const char *fnName, int fiberId);

// Lifecycle. rumka_init() blocks imports from files when fileSystemEnabled is false.
UMKA_API Umka *rumka_alloc(void);
UMKA_API bool rumka_init(Umka *umka, const char *fileName, const char *sourceString, int stackSize, int argc,
                         char **argv, bool fileSystemEnabled, bool implLibsEnabled,
                         UmkaWarningCallback warningCallback);
UMKA_API void rumka_free(Umka *umka);

// Before compiling. All return RUMKA_OK or RUMKA_ERROR; rumka_add_module() and
// rumka_add_host() also return RUMKA_DEAD for a name that is taken.
UMKA_API int rumka_add_module(Umka *umka, const char *fileName, const char *sourceString);
UMKA_API int rumka_add_host(Umka *umka, const char *name, RumkaHost *host);
UMKA_API bool rumka_compile(Umka *umka);

// Running. frames receives the call stack of a failure and count its length.
UMKA_API int rumka_run(Umka *umka, RumkaFrame *frames, int capacity, int *count);
UMKA_API int rumka_call(Umka *umka, UmkaFuncContext *fn, RumkaFrame *frames, int capacity, int *count);
UMKA_API bool rumka_set_hook(Umka *umka, RumkaHook hook, void *data);
UMKA_API int rumka_stack(Umka *umka, RumkaFrame *frames, int capacity);
UMKA_API bool rumka_alive(Umka *umka);

// Looking up what was compiled.
UMKA_API bool rumka_regularize(Umka *umka, const char *path, char *buffer);
UMKA_API const UmkaType *rumka_find_function(Umka *umka, const char *module, const char *name, int64_t *entryOffset);
// Whether a prototype in the program was linked to the host function, and that prototype.
UMKA_API bool rumka_host_used(Umka *umka, const char *name);
UMKA_API const UmkaType *rumka_find_prototype(Umka *umka, const char *name, const char **fileName, int *line);

// Parameter layout of a function type, needed to build an UmkaFuncContext.
UMKA_API const void *rumka_layout(Umka *umka, const UmkaType *fnType);
UMKA_API int rumka_layout_param_slots(const void *layout);
UMKA_API int rumka_layout_param_slot(const void *layout, int index);
UMKA_API int rumka_layout_upvalue_slot(const void *layout);
UMKA_API void rumka_set_layout(UmkaStackSlot *params, const void *layout);

// Types.
UMKA_API int rumka_type_kind(const UmkaType *type);
UMKA_API bool rumka_type_is_enum(const UmkaType *type);
UMKA_API const UmkaType *rumka_type_base(const UmkaType *type);
UMKA_API int rumka_type_len(const UmkaType *type);
UMKA_API int rumka_type_size(const UmkaType *type);
UMKA_API bool rumka_type_field(const UmkaType *type, int index, const char **name, const UmkaType **fieldType,
                               int *offset);
UMKA_API const UmkaType *rumka_type_map_key(const UmkaType *type);
UMKA_API const UmkaType *rumka_type_map_item(const UmkaType *type);
UMKA_API const UmkaType *rumka_type_closure_fn(const UmkaType *type);
UMKA_API int rumka_sig_params(const UmkaType *fnType);
UMKA_API const UmkaType *rumka_sig_param(const UmkaType *fnType, int index);
UMKA_API const UmkaType *rumka_sig_result(const UmkaType *fnType);
UMKA_API bool rumka_type_equivalent(const UmkaType *left, const UmkaType *right);
UMKA_API void rumka_type_spelling(Umka *umka, const UmkaType *type, char *buffer);
UMKA_API const UmkaType *rumka_scalar_type(Umka *umka, int kind);
UMKA_API const UmkaType *rumka_pointer_to(Umka *umka, const UmkaType *base);

// Values. The allocating functions return NULL or false when Umka failed, which
// terminates the interpreter.
UMKA_API char *rumka_make_str(Umka *umka, const char *str);
UMKA_API bool rumka_make_dynarray(Umka *umka, void *array, const UmkaType *type, int len);
UMKA_API void *rumka_make_value(Umka *umka, const UmkaType *type);
UMKA_API bool rumka_map_init(Umka *umka, void *map, const UmkaType *type);
UMKA_API void *rumka_map_insert(Umka *umka, void *map, void *key);
UMKA_API bool rumka_inc_ref(Umka *umka, void *ptr);
UMKA_API void rumka_dec_ref(Umka *umka, void *ptr);
UMKA_API int rumka_host_refs(Umka *umka);
UMKA_API int64_t rumka_memory_usage(Umka *umka);
UMKA_API int rumka_dynarray_len(const void *array);
UMKA_API void *rumka_dynarray_data(const void *array);
UMKA_API int rumka_map_len(const void *map);
UMKA_API int rumka_map_entries(const void *map, void **keys, void **items, int capacity);
UMKA_API void rumka_closure_get(const void *closure, int64_t *entryOffset, void **self, const UmkaType **selfType);
UMKA_API void rumka_closure_set(void *closure, int64_t entryOffset, void *self, const UmkaType *selfType);
UMKA_API void rumka_any_get(const void *any, void **self, const UmkaType **selfType);
UMKA_API void rumka_any_set(void *any, void *self, const UmkaType *selfType);

#if defined(__cplusplus)
}
#endif

#endif // RUMKA_SHIM_H_INCLUDED
