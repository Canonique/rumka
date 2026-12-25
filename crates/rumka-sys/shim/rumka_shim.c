// SPDX-FileCopyrightText: 2026 Canonique <contact@canonique.co>
// SPDX-License-Identifier: BSD-2-Clause

// See rumka_shim.h. This file is compiled with Umka and reads its internal
// structures; the vendored sources stay unmodified.

#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include <setjmp.h>

#include "umka_compiler.h"
#include "rumka_shim.h"

#if defined(_MSC_VER)
    #define RUMKA_THREAD_LOCAL __declspec(thread)
#else
    #define RUMKA_THREAD_LOCAL _Thread_local
#endif

// A compile-time assertion that every C compiler this builds with accepts.
#define RUMKA_ASSERT(name, condition) typedef char rumka_assert_##name[(condition) ? 1 : -1]

RUMKA_ASSERT(none,      RUMKA_KIND_NONE      == TYPE_NONE);
RUMKA_ASSERT(forward,   RUMKA_KIND_FORWARD   == TYPE_FORWARD);
RUMKA_ASSERT(void_,     RUMKA_KIND_VOID      == TYPE_VOID);
RUMKA_ASSERT(null,      RUMKA_KIND_NULL      == TYPE_NULL);
RUMKA_ASSERT(int8,      RUMKA_KIND_INT8      == TYPE_INT8);
RUMKA_ASSERT(int16,     RUMKA_KIND_INT16     == TYPE_INT16);
RUMKA_ASSERT(int32,     RUMKA_KIND_INT32     == TYPE_INT32);
RUMKA_ASSERT(int_,      RUMKA_KIND_INT       == TYPE_INT);
RUMKA_ASSERT(uint8,     RUMKA_KIND_UINT8     == TYPE_UINT8);
RUMKA_ASSERT(uint16,    RUMKA_KIND_UINT16    == TYPE_UINT16);
RUMKA_ASSERT(uint32,    RUMKA_KIND_UINT32    == TYPE_UINT32);
RUMKA_ASSERT(uint,      RUMKA_KIND_UINT      == TYPE_UINT);
RUMKA_ASSERT(bool_,     RUMKA_KIND_BOOL      == TYPE_BOOL);
RUMKA_ASSERT(char_,     RUMKA_KIND_CHAR      == TYPE_CHAR);
RUMKA_ASSERT(real32,    RUMKA_KIND_REAL32    == TYPE_REAL32);
RUMKA_ASSERT(real,      RUMKA_KIND_REAL      == TYPE_REAL);
RUMKA_ASSERT(ptr,       RUMKA_KIND_PTR       == TYPE_PTR);
RUMKA_ASSERT(array,     RUMKA_KIND_ARRAY     == TYPE_ARRAY);
RUMKA_ASSERT(dynarray,  RUMKA_KIND_DYNARRAY  == TYPE_DYNARRAY);
RUMKA_ASSERT(str,       RUMKA_KIND_STR       == TYPE_STR);
RUMKA_ASSERT(map,       RUMKA_KIND_MAP       == TYPE_MAP);
RUMKA_ASSERT(struct_,   RUMKA_KIND_STRUCT    == TYPE_STRUCT);
RUMKA_ASSERT(interface, RUMKA_KIND_INTERFACE == TYPE_INTERFACE);
RUMKA_ASSERT(closure,   RUMKA_KIND_CLOSURE   == TYPE_CLOSURE);
RUMKA_ASSERT(fiber,     RUMKA_KIND_FIBER     == TYPE_FIBER);
RUMKA_ASSERT(fn,        RUMKA_KIND_FN        == TYPE_FN);
// The Rust layer passes stack slots by value and reads them as 8 bytes.
RUMKA_ASSERT(slot,      sizeof(UmkaStackSlot) == 8);
RUMKA_ASSERT(name_size, RUMKA_NAME_SIZE      == DEFAULT_STR_LEN + 1);

// Runs body with a jmp_buf of its own; failed tells whether Umka raised an error.
// The caller's jmp_buf is put back afterwards, so an error raised later never
// lands in a frame that has returned.
#define RUMKA_GUARDED(umka, failed, body)                                  \
    do                                                                     \
    {                                                                      \
        jmp_buf rumkaSaved;                                                \
        memcpy(&rumkaSaved, &(umka)->error.jumper, sizeof(jmp_buf));       \
        if (setjmp((umka)->error.jumper) == 0)                             \
        {                                                                  \
            body;                                                          \
            (failed) = false;                                              \
        }                                                                  \
        else                                                               \
            (failed) = true;                                               \
        memcpy(&(umka)->error.jumper, &rumkaSaved, sizeof(jmp_buf));       \
    } while (0)


// The interpreter that is executing on this thread, for the hooks, which Umka
// calls without any user data.
static RUMKA_THREAD_LOCAL Umka *rumkaCurrent;


typedef struct
{
    RumkaHook hook;
    void *data;
} RumkaState;


// Lifecycle

// The path without the current folder in front. On Windows the folder is as the
// system spells it, with backslashes, and Umka writes the path with slashes.
static const char *rumkaWithoutFolder(const char *path, const char *folder)
{
    const char *rest = path;
    for (; *folder; folder++, rest++)
    {
        const bool separators = (*rest == '/' || *rest == '\\') && (*folder == '/' || *folder == '\\');
        if (*rest != *folder && !separators)
            return path;
    }
    return rest;
}


static const char *rumkaNoFiles(Umka *umka, const char *fileName)
{
    fileName = rumkaWithoutFolder(fileName, umka->modules.curFolder);

    // Only C frames are below, up to the setjmp() of umkaCompile()
    umka->error.handler(umka->error.context, "Cannot import %s: file system access is off", fileName);
    return NULL;
}


UMKA_API Umka *rumka_alloc(void)
{
    return umkaAlloc();
}


UMKA_API bool rumka_init(Umka *umka, const char *fileName, const char *sourceString, int stackSize, int argc,
                         char **argv, bool fileSystemEnabled, bool implLibsEnabled,
                         UmkaWarningCallback warningCallback)
{
    return umkaInit(umka, fileName, sourceString, stackSize, fileSystemEnabled ? NULL : rumkaNoFiles, argc, argv,
                    fileSystemEnabled, implLibsEnabled, warningCallback);
}


UMKA_API void rumka_free(Umka *umka)
{
    umkaFree(umka);
}


// Before compiling

UMKA_API int rumka_add_module(Umka *umka, const char *fileName, const char *sourceString)
{
    bool failed = false;
    bool added = false;
    RUMKA_GUARDED(umka, failed, added = umkaAddModule(umka, fileName, sourceString));
    if (failed)
        return RUMKA_ERROR;
    return added ? RUMKA_OK : RUMKA_DEAD;
}


static bool rumkaIsStructured(const UmkaType *type)
{
    return typeStructured(type);
}


// The one external function behind every host function: the upvalue says which
static void rumkaHostCall(UmkaStackSlot *params, UmkaStackSlot *result)
{
    Umka *umka = umkaGetInstance(result);
    const RumkaHost *host = umkaGetUpvalue(params)->self;
    const UmkaType *type = umkaGetResultType(params, result);
    int failed;

    if (rumkaIsStructured(type))
    {
        // umkaGetResult() overwrites the slot with the pointer to the caller's storage. A call back into Umka
        // reuses the register that holds the slot, so the pointer is put back afterwards.
        void *storage = umkaGetResult(params, result)->ptrVal;
        failed = host->invoke(host->data, umka, params, type, storage);
        result->ptrVal = storage;
    }
    else
    {
        UmkaStackSlot value = {0};
        failed = host->invoke(host->data, umka, params, type, &value);
        *result = value;
    }

    // The Rust code has returned, so this jumps over C frames only. A call back into Umka that failed has
    // terminated the interpreter even if the host function ignored it.
    if (failed || !umkaAlive(umka))
        umka->error.runtimeHandler(umka->error.context, ERR_RUNTIME, "%s", "Host function failed");
}


UMKA_API int rumka_add_host(Umka *umka, const char *name, RumkaHost *host)
{
    bool failed = false;
    bool added = false;
    RUMKA_GUARDED(umka, failed, added = umkaAddClosure(umka, name, rumkaHostCall, host));
    if (failed)
        return RUMKA_ERROR;
    return added ? RUMKA_OK : RUMKA_DEAD;
}


UMKA_API bool rumka_compile(Umka *umka)
{
    return umkaCompile(umka);
}


// Running

UMKA_API int rumka_stack(Umka *umka, RumkaFrame *frames, int capacity)
{
    const Fiber *fiber = umka->vm.fiber;
    if (!fiber->debugPerInstr)
        return 0;

    const Slot *base = fiber->base;
    int ip = fiber->ip;
    int count = 0;

    while (count < capacity && ip >= 0)
    {
        // Unwinding gives a caller's return address, whose debug information is that of whatever follows
        // the call, often on the next line. The call is the instruction before it.
        const DebugInfo *debug = &fiber->debugPerInstr[count > 0 && ip > 0 ? ip - 1 : ip];
        frames[count].fileName = debug->fileName ? debug->fileName : "<unknown>";
        frames[count].fnName = debug->fnName ? debug->fnName : "<unknown>";
        frames[count].line = debug->line;
        count++;

        if (!vmUnwindCallStack(&umka->vm, &base, &ip))
            break;
    }

    return count;
}


// Whether the fiber stopped in a call of exit(), whose code is the program's own
static bool rumkaIsExit(const Fiber *fiber)
{
    if (!fiber->code || fiber->ip < 0)
        return false;

    const Instruction *instruction = &fiber->code[fiber->ip];
    return instruction->opcode == OP_CALL_BUILTIN && instruction->operand.builtinVal == BUILTIN_EXIT;
}


// Calls an Umka function. Every entry into the virtual machine, nested ones
// included, has its own landing point here, so no error leaves the C frames.
static int rumkaEnter(Umka *umka, UmkaFuncContext *fn, RumkaFrame *frames, int capacity, int *count)
{
    VM *vm = &umka->vm;
    *count = 0;

    if (!umkaAlive(umka))
        return RUMKA_DEAD;

    // A call from a fiber could leave that fiber switched away or collected under the outer call
    Fiber *fiber = vm->fiber;
    if (fiber != vm->mainFiber)
        return RUMKA_IN_FIBER;

    // vmCall() pushes the parameters without checking the room for them
    const StackFrameLayout *layout = *vmGetStackFrameLayout(fn->params);
    if (fiber->top - fiber->stack - layout->numParamSlots - 1 < MEM_MIN_FREE_STACK)
        return RUMKA_NO_STACK;

    jmp_buf saved;
    memcpy(&saved, &umka->error.jumper, sizeof(jmp_buf));

    const int nesting = umka->error.jumperNesting;
    Slot *const top = fiber->top;
    Slot *const base = fiber->base;
    const int ip = fiber->ip;
    const int callNesting = vm->callNesting;
    Umka *const previous = rumkaCurrent;
    rumkaCurrent = umka;

    volatile int status = RUMKA_OK;

    if (setjmp(umka->error.jumper) == 0)
    {
        umka->error.jumperNesting++;
        compilerCall(umka, fn);

        if (vm->fiber != fiber || fiber->top != top || fiber->base != base)
        {
            vm->fiber = fiber;
            fiber->ip = ip;
            umka->error.runtimeHandler(umka->error.context, ERR_RUNTIME, "%s",
                                       "The called function returned on another fiber");
        }
    }
    else
    {
        status = rumkaIsExit(vm->fiber) ? RUMKA_EXIT : RUMKA_ERROR;
        *count = rumka_stack(umka, frames, capacity);

        vm->fiber = fiber;
        fiber->top = top;
        fiber->base = base;
        vm->callNesting = callNesting;
    }

    // After a call from the host, the instruction pointer holds the "return from the VM" mark; the error
    // handlers index the debug information with it
    fiber->ip = ip;
    umka->error.jumperNesting = nesting;
    memcpy(&umka->error.jumper, &saved, sizeof(jmp_buf));
    rumkaCurrent = previous;

    // What the script printed comes before what the host prints next
    fflush(stdout);

    return status;
}


UMKA_API int rumka_run(Umka *umka, RumkaFrame *frames, int capacity, int *count)
{
    *count = 0;
    if (umka->mainFn.entryOffset <= 0)
        return umkaAlive(umka) ? RUMKA_OK : RUMKA_DEAD;
    return rumkaEnter(umka, &umka->mainFn, frames, capacity, count);
}


UMKA_API int rumka_call(Umka *umka, UmkaFuncContext *fn, RumkaFrame *frames, int capacity, int *count)
{
    return rumkaEnter(umka, fn, frames, capacity, count);
}


static void rumkaHook(int event, const char *fileName, const char *fnName, int fiberId)
{
    Umka *umka = rumkaCurrent;
    if (!umka || !umka->metadata)
        return;

    const RumkaState *state = umka->metadata;
    if (state->hook(state->data, event, fileName, fnName, fiberId))
        umka->error.runtimeHandler(umka->error.context, ERR_RUNTIME, "%s", "Stopped by the host");
}


static void rumkaHookOnCall(const char *fileName, const char *fnName, int fiberId)
{
    rumkaHook(UMKA_HOOK_CALL, fileName, fnName, fiberId);
}


static void rumkaHookOnReturn(const char *fileName, const char *fnName, int fiberId)
{
    rumkaHook(UMKA_HOOK_RETURN, fileName, fnName, fiberId);
}


static void rumkaHookOnResume(const char *fileName, const char *fnName, int fiberId)
{
    rumkaHook(UMKA_HOOK_RESUME, fileName, fnName, fiberId);
}


UMKA_API bool rumka_set_hook(Umka *umka, RumkaHook hook, void *data)
{
    bool failed = false;
    RumkaState *state = NULL;
    RUMKA_GUARDED(umka, failed, state = storageAdd(&umka->storage, sizeof(RumkaState)));
    if (failed)
        return false;

    state->hook = hook;
    state->data = data;
    umkaSetMetadata(umka, state);

    umkaSetHook(umka, UMKA_HOOK_CALL, rumkaHookOnCall);
    umkaSetHook(umka, UMKA_HOOK_RETURN, rumkaHookOnReturn);
    umkaSetHook(umka, UMKA_HOOK_RESUME, rumkaHookOnResume);
    return true;
}


UMKA_API bool rumka_alive(Umka *umka)
{
    return umkaAlive(umka);
}


// Looking up what was compiled

UMKA_API bool rumka_regularize(Umka *umka, const char *path, char *buffer)
{
    bool failed = false;
    bool ok = false;
    RUMKA_GUARDED(umka, failed,
                  ok = moduleRegularizePath(&umka->modules, path, umka->modules.curFolder, buffer,
                                            DEFAULT_STR_LEN + 1));
    return !failed && ok;
}


UMKA_API const UmkaType *rumka_find_function(Umka *umka, const char *module, const char *name, int64_t *entryOffset)
{
    int index = 1;  // The main module: 0 holds the built-in identifiers
    if (module)
    {
        char path[DEFAULT_STR_LEN + 1] = "";
        if (!rumka_regularize(umka, module, path))
            return NULL;
        index = moduleFind(&umka->modules, path);
    }
    if (index < 0 || index >= umka->modules.numModules)
        return NULL;

    for (const Ident *ident = umka->idents.first; ident; ident = ident->next)
    {
        if (ident->module == index && ident->block == 0 && ident->kind == IDENT_CONST &&
            ident->type->kind == TYPE_FN && !ident->type->sig->isMethod && ident->offset > 0 &&
            strcmp(ident->name, name) == 0)
        {
            *entryOffset = ident->offset;
            return ident->type;
        }
    }
    return NULL;
}


UMKA_API bool rumka_host_used(Umka *umka, const char *name)
{
    const External *external = externalFind(&umka->externals, name);
    return external && external->resolved;
}


UMKA_API const UmkaType *rumka_find_prototype(Umka *umka, const char *name, const char **fileName, int *line)
{
    if (!rumka_host_used(umka, name))
        return NULL;

    for (const Ident *ident = umka->idents.first; ident; ident = ident->next)
    {
        if (ident->block == 0 && ident->kind == IDENT_CONST && ident->type->kind == TYPE_FN &&
            ident->prototypeOffset >= 0 && strcmp(ident->name, name) == 0)
        {
            *fileName = ident->debug.fileName;
            *line = ident->debug.line;
            return ident->type;
        }
    }
    return NULL;
}


// Parameter layouts

UMKA_API const void *rumka_layout(Umka *umka, const UmkaType *fnType)
{
    bool failed = false;
    const StackFrameLayout *layout = NULL;
    RUMKA_GUARDED(umka, failed, layout = typeMakeStackFrameLayout(&umka->types, fnType->sig, 0));
    return failed ? NULL : layout;
}


UMKA_API int rumka_layout_param_slots(const void *layout)
{
    return ((const StackFrameLayout *)layout)->numParamSlots;
}


UMKA_API int rumka_layout_param_slot(const void *layout, int index)
{
    return ((const StackFrameLayout *)layout)->param[index + 1].firstSlotIndex;  // + 1 to skip the upvalues
}


UMKA_API int rumka_layout_upvalue_slot(const void *layout)
{
    return ((const StackFrameLayout *)layout)->param[0].firstSlotIndex;
}


UMKA_API void rumka_set_layout(UmkaStackSlot *params, const void *layout)
{
    *vmGetStackFrameLayout(params) = layout;
}


// Types

UMKA_API int rumka_type_kind(const UmkaType *type)
{
    return type->kind;
}


UMKA_API bool rumka_type_is_enum(const UmkaType *type)
{
    return typeKindIntegerOrEnum(type->kind) && type->isEnum;
}


UMKA_API const UmkaType *rumka_type_base(const UmkaType *type)
{
    return umkaGetBaseType(type);
}


UMKA_API int rumka_type_len(const UmkaType *type)
{
    return type->kind == TYPE_ARRAY || type->kind == TYPE_STRUCT || type->kind == TYPE_INTERFACE ? type->numItems : 0;
}


UMKA_API int rumka_type_size(const UmkaType *type)
{
    return type->size;
}


UMKA_API bool rumka_type_field(const UmkaType *type, int index, const char **name, const UmkaType **fieldType,
                               int *offset)
{
    if (type->kind != TYPE_STRUCT || index < 0 || index >= type->numItems)
        return false;

    *name = type->field[index]->name;
    *fieldType = type->field[index]->type;
    *offset = type->field[index]->offset;
    return true;
}


UMKA_API const UmkaType *rumka_type_map_key(const UmkaType *type)
{
    return umkaGetMapKeyType(type);
}


UMKA_API const UmkaType *rumka_type_map_item(const UmkaType *type)
{
    return umkaGetMapItemType(type);
}


UMKA_API const UmkaType *rumka_type_closure_fn(const UmkaType *type)
{
    return type->kind == TYPE_CLOSURE ? type->field[0]->type : NULL;
}


UMKA_API int rumka_sig_params(const UmkaType *fnType)
{
    // Without the upvalues in front and the pointer to a structured result at the end
    return fnType->sig->numParams - 1 - (typeStructured(fnType->sig->resultType) ? 1 : 0);
}


UMKA_API const UmkaType *rumka_sig_param(const UmkaType *fnType, int index)
{
    if (index < 0 || index >= rumka_sig_params(fnType))
        return NULL;
    return fnType->sig->param[index + 1]->type;
}


UMKA_API const UmkaType *rumka_sig_result(const UmkaType *fnType)
{
    return fnType->sig->resultType;
}


UMKA_API bool rumka_type_equivalent(const UmkaType *left, const UmkaType *right)
{
    return typeEquivalent(left, right);
}


UMKA_API void rumka_type_spelling(Umka *umka, const UmkaType *type, char *buffer)
{
    typeSpelling(&umka->types, type, buffer);
}


UMKA_API const UmkaType *rumka_scalar_type(Umka *umka, int kind)
{
    const PredeclaredTypes *types = &umka->types.predecl;
    switch (kind)
    {
        case TYPE_INT8:   return types->int8Type;
        case TYPE_INT16:  return types->int16Type;
        case TYPE_INT32:  return types->int32Type;
        case TYPE_INT:    return types->intType;
        case TYPE_UINT8:  return types->uint8Type;
        case TYPE_UINT16: return types->uint16Type;
        case TYPE_UINT32: return types->uint32Type;
        case TYPE_UINT:   return types->uintType;
        case TYPE_BOOL:   return types->boolType;
        case TYPE_CHAR:   return types->charType;
        case TYPE_REAL32: return types->real32Type;
        case TYPE_REAL:   return types->realType;
        case TYPE_STR:    return types->strType;
        default:          return NULL;
    }
}


UMKA_API const UmkaType *rumka_pointer_to(Umka *umka, const UmkaType *base)
{
    bool failed = false;
    const UmkaType *type = NULL;
    RUMKA_GUARDED(umka, failed, type = typeAddPtrTo(&umka->types, &umka->blocks, base));
    return failed ? NULL : type;
}


// Values

UMKA_API char *rumka_make_str(Umka *umka, const char *str)
{
    bool failed = false;
    char *result = NULL;
    RUMKA_GUARDED(umka, failed, result = umkaMakeStr(umka, str));
    return failed ? NULL : result;
}


UMKA_API bool rumka_make_dynarray(Umka *umka, void *array, const UmkaType *type, int len)
{
    bool failed = false;
    RUMKA_GUARDED(umka, failed, umkaMakeDynArray(umka, array, type, len));
    return !failed;
}


UMKA_API void *rumka_make_value(Umka *umka, const UmkaType *type)
{
    bool failed = false;
    void *value = NULL;
    RUMKA_GUARDED(umka, failed, value = umkaMakeStruct(umka, type));
    return failed ? NULL : value;
}


UMKA_API bool rumka_map_init(Umka *umka, void *map, const UmkaType *type)
{
    // The same as the VM does for a new map: a root node of the node type, which holds the length
    MapNode *root = rumka_make_value(umka, type->base);
    if (!root)
        return false;

    ((Map *)map)->type = type;
    ((Map *)map)->root = (struct tagMapNode *)root;
    return true;
}


UMKA_API void *rumka_map_insert(Umka *umka, void *map, void *key)
{
    bool failed = false;
    void *item = NULL;
    RUMKA_GUARDED(umka, failed, item = umkaGetMapItem(umka, map, key));
    return failed ? NULL : item;
}


UMKA_API bool rumka_inc_ref(Umka *umka, void *ptr)
{
    bool failed = false;
    RUMKA_GUARDED(umka, failed, umkaIncRef(umka, ptr));
    return !failed;
}


UMKA_API void rumka_dec_ref(Umka *umka, void *ptr)
{
    umkaDecRef(umka, ptr);
}


UMKA_API int rumka_host_refs(Umka *umka)
{
    return umka->vm.pages.hostRoots.len;
}


UMKA_API int64_t rumka_memory_usage(Umka *umka)
{
    return umkaGetMemUsage(umka);
}


UMKA_API int rumka_dynarray_len(const void *array)
{
    return umkaGetDynArrayLen(array);
}


UMKA_API void *rumka_dynarray_data(const void *array)
{
    return ((const DynArray *)array)->data;
}


UMKA_API int rumka_map_len(const void *map)
{
    const Map *actual = map;
    return actual->root ? (int)((const MapNode *)actual->root)->len : 0;
}


static void rumkaMapWalk(const MapNode *node, void **keys, void **items, int capacity, int *count)
{
    if (node->left)
        rumkaMapWalk(node->left, keys, items, capacity, count);

    if (node->key && *count < capacity)
    {
        keys[*count] = node->key;
        items[*count] = node->data;
        (*count)++;
    }

    if (node->right)
        rumkaMapWalk(node->right, keys, items, capacity, count);
}


UMKA_API int rumka_map_entries(const void *map, void **keys, void **items, int capacity)
{
    const Map *actual = map;
    int count = 0;
    if (actual->root)
        rumkaMapWalk((const MapNode *)actual->root, keys, items, capacity, &count);
    return count;
}


UMKA_API void rumka_closure_get(const void *closure, int64_t *entryOffset, void **self, const UmkaType **selfType)
{
    const Closure *value = closure;
    *entryOffset = value->entryOffset;
    *self = value->upvalue.self;
    *selfType = value->upvalue.selfType;
}


UMKA_API void rumka_closure_set(void *closure, int64_t entryOffset, void *self, const UmkaType *selfType)
{
    Closure *value = closure;
    value->entryOffset = entryOffset;
    value->upvalue.self = self;
    value->upvalue.selfType = selfType;
}


UMKA_API void rumka_any_get(const void *any, void **self, const UmkaType **selfType)
{
    const Interface *value = any;
    *self = value->self;
    *selfType = value->selfType;
}


UMKA_API void rumka_any_set(void *any, void *self, const UmkaType *selfType)
{
    Interface *value = any;
    value->self = self;
    value->selfType = selfType;
}
