// SPDX-License-Identifier: GPL-3.0-or-later
// typeinfo.cc - run-time type information for Warpine's C++ runtime
// (ADR-0103): std::type_info, the ABI's type_info classes (whose virtual
// tables the compilers refer to), the type_info objects of the fundamental
// types, catch matching and dynamic_cast. From the Itanium C++ ABI,
// section 2.9 (run-time type information).
#include "cxxabi_internal.h"
#include <cstring>
#include <cstdint>

namespace std {

type_info::~type_info() {}

// Two type_info objects name the same type when their names are equal;
// a name starting with '*' belongs to one program and compares by address.
bool type_info::operator==(const type_info &other) const noexcept
{
    if (__type_name == other.__type_name) return true;
    if (__type_name[0] == '*' || other.__type_name[0] == '*') return false;
    return std::strcmp(__type_name, other.__type_name) == 0;
}

bool type_info::before(const type_info &other) const noexcept
{
    return std::strcmp(name(), other.name()) < 0;
}

size_t type_info::hash_code() const noexcept
{
    size_t h = 2166136261u;
    for (const char *p = name(); *p; p++) h = (h ^ static_cast<unsigned char>(*p)) * 16777619u;
    return h;
}

bad_cast::~bad_cast() noexcept {}
const char *bad_cast::what() const noexcept { return "std::bad_cast"; }
bad_typeid::~bad_typeid() noexcept {}
const char *bad_typeid::what() const noexcept { return "std::bad_typeid"; }

} // namespace std

namespace __cxxabiv1 {

__shim_type_info::~__shim_type_info() {}
tinfo_kind __shim_type_info::kind() const { return tinfo_kind::other; }
// The key function: its definition makes the compiler emit the type_info
// objects of the fundamental types (int, const char *, ...) here.
__fundamental_type_info::~__fundamental_type_info() {}
tinfo_kind __fundamental_type_info::kind() const { return tinfo_kind::fundamental; }
__array_type_info::~__array_type_info() {}
__function_type_info::~__function_type_info() {}
tinfo_kind __function_type_info::kind() const { return tinfo_kind::function; }
__enum_type_info::~__enum_type_info() {}
__class_type_info::~__class_type_info() {}
tinfo_kind __class_type_info::kind() const { return tinfo_kind::class_type; }
__si_class_type_info::~__si_class_type_info() {}
tinfo_kind __si_class_type_info::kind() const { return tinfo_kind::si_class; }
__vmi_class_type_info::~__vmi_class_type_info() {}
tinfo_kind __vmi_class_type_info::kind() const { return tinfo_kind::vmi_class; }
__pbase_type_info::~__pbase_type_info() {}
__pointer_type_info::~__pointer_type_info() {}
tinfo_kind __pointer_type_info::kind() const { return tinfo_kind::pointer; }
__pointer_to_member_type_info::~__pointer_to_member_type_info() {}
tinfo_kind __pointer_to_member_type_info::kind() const { return tinfo_kind::member_pointer; }

static tinfo_kind kind_of(const std::type_info *t)
{
    return static_cast<const __shim_type_info *>(t)->kind();
}

// Where a subobject is: its address, or for a null pointer, which has no
// virtual table to read, its offset in the virtual base `virt` (an object
// has one of each), else in the whole object.
struct place {
    const char *obj;
    const std::type_info *virt;
    ptrdiff_t offset;

    bool operator==(const place &o) const
    {
        if (obj || o.obj) return obj == o.obj;
        return offset == o.offset && (virt == o.virt || (virt && o.virt && *virt == *o.virt));
    }
};

static place base_place(const place &p, const __base_class_type_info &b)
{
    long offset = b.__offset_flags >> __base_class_type_info::__offset_shift;
    bool is_virtual = b.__offset_flags & __base_class_type_info::__virtual_mask;
    if (!p.obj) return is_virtual ? place{nullptr, b.__base_type, 0} : place{nullptr, p.virt, p.offset + offset};
    if (is_virtual) {
        const char *vtable = *reinterpret_cast<const char *const *>(p.obj);
        offset = *reinterpret_cast<const ptrdiff_t *>(vtable + offset);
    }
    return place{p.obj + offset, nullptr, 0};
}

// Calls `met(place, is_public)` for every subobject of type `target` in
// the class `type` at `p`, once for each way to it: a virtual base may be
// met several times. `is_public`: that way goes through public bases only.
template <class F>
static void each_subobject(const __class_type_info *type, const place &p, const std::type_info &target, bool is_public,
                           F &met)
{
    if (*type == target) { met(p, is_public); return; }
    if (type->kind() == tinfo_kind::si_class) {
        each_subobject(static_cast<const __si_class_type_info *>(type)->__base_type, p, target, is_public, met);
    } else if (type->kind() == tinfo_kind::vmi_class) {
        auto vmi = static_cast<const __vmi_class_type_info *>(type);
        for (unsigned i = 0; i < vmi->__base_count; i++) {
            const __base_class_type_info &b = vmi->__base_info[i];
            each_subobject(b.__base_type, base_place(p, b), target,
                           is_public && (b.__offset_flags & __base_class_type_info::__public_mask), met);
        }
    }
}

// The one subobject that was met, when it was one.
struct only {
    place at{};
    bool any = false, several = false, is_public = false;

    void met(const place &p, bool pub)
    {
        if (!any) at = p;
        else if (!(p == at)) several = true;
        any = true;
        is_public |= pub;
    }
    bool good() const { return any && !several && is_public; }
};

// The public base of type `target` of the class `type` at `obj` (null: of
// a null pointer, which stays one), when there is exactly one.
static bool find_public_base(const __class_type_info *type, const char *obj, const std::type_info *target,
                             const char **found)
{
    only base;
    auto met = [&](const place &p, bool pub) { base.met(p, pub); };
    each_subobject(type, place{obj, nullptr, 0}, *target, true, met);
    if (base.good()) *found = base.at.obj;
    return base.good();
}

// Pointer conversions a handler accepts: the same type with at least the
// thrown pointer's qualifiers, void * for object pointers, a public base.
static bool can_catch_pointer(const __pbase_type_info *c, const __pbase_type_info *t, void **thrown)
{
    if (t->__flags & ~c->__flags & (__pbase_type_info::__const_mask | __pbase_type_info::__volatile_mask))
        return false;
    const std::type_info *cp = c->__pointee, *tp = t->__pointee;
    if (*cp == *tp) return true;
    // void * catches any object pointer (not a function pointer).
    if (std::strcmp(cp->name(), "v") == 0) return kind_of(tp) != tinfo_kind::function;
    tinfo_kind ck = kind_of(cp), tk = kind_of(tp);
    if (ck == tinfo_kind::pointer && tk == tinfo_kind::pointer) {
        // Deeper levels convert only when every outer level is const.
        if (!(c->__flags & __pbase_type_info::__const_mask)) return false;
        void *dummy = nullptr;
        return can_catch_pointer(static_cast<const __pbase_type_info *>(cp),
                                 static_cast<const __pbase_type_info *>(tp), &dummy);
    }
    if ((tk == tinfo_kind::class_type || tk == tinfo_kind::si_class || tk == tinfo_kind::vmi_class) &&
        (ck == tinfo_kind::class_type || ck == tinfo_kind::si_class || ck == tinfo_kind::vmi_class)) {
        const char *found = nullptr;
        if (!find_public_base(static_cast<const __class_type_info *>(tp), static_cast<const char *>(*thrown), cp, &found))
            return false;
        *thrown = const_cast<char *>(found);
        return true;
    }
    return false;
}

bool can_catch(const std::type_info *catch_type, const std::type_info *thrown_type, void **thrown)
{
    if (!catch_type) return true;            // catch (...)
    tinfo_kind ck = kind_of(catch_type), tk = kind_of(thrown_type);
    if (tk == tinfo_kind::pointer) *thrown = *static_cast<void **>(*thrown);
    if (*catch_type == *thrown_type) return true;
    // nullptr_t converts to any pointer.
    if (std::strcmp(thrown_type->name(), "Dn") == 0 && (ck == tinfo_kind::pointer || ck == tinfo_kind::member_pointer)) {
        *thrown = nullptr;
        return true;
    }
    if (ck == tinfo_kind::pointer && tk == tinfo_kind::pointer)
        return can_catch_pointer(static_cast<const __pbase_type_info *>(catch_type),
                                 static_cast<const __pbase_type_info *>(thrown_type), thrown);
    if ((tk == tinfo_kind::si_class || tk == tinfo_kind::vmi_class) &&
        (ck == tinfo_kind::class_type || ck == tinfo_kind::si_class || ck == tinfo_kind::vmi_class)) {
        const char *found = nullptr;
        if (!find_public_base(static_cast<const __class_type_info *>(thrown_type), static_cast<const char *>(*thrown),
                              catch_type, &found))
            return false;
        *thrown = const_cast<char *>(found);
        return true;
    }
    return false;
}

extern "C" void *__dynamic_cast(const void *src_ptr, const __class_type_info *src_type,
                                const __class_type_info *dst_type, ptrdiff_t src2dst)
{
    (void)src2dst;
    // The most derived object: its offset and type_info sit before the
    // address point of the virtual table.
    const char *const *vtable = *static_cast<const char *const *const *>(src_ptr);
    ptrdiff_t to_top = reinterpret_cast<const ptrdiff_t *>(vtable)[-2];
    const __class_type_info *whole_type = reinterpret_cast<const __class_type_info *const *>(vtable)[-1];
    const char *whole = static_cast<const char *>(src_ptr) + to_top;
    const place top{whole, nullptr, 0}, src{static_cast<const char *>(src_ptr), nullptr, 0};

    // [expr.dynamic.cast]: the one object of the target type that the
    // source is a base of, when it is a public one ...
    only derived;
    auto each_target = [&](const place &t, bool) {
        bool is_base = false, pub = false;
        auto met = [&](const place &p, bool way) { if (p == src) { is_base = true; pub |= way; } };
        each_subobject(dst_type, t, *src_type, true, met);
        if (is_base) derived.met(t, pub);
    };
    each_subobject(whole_type, top, *dst_type, true, each_target);
    if (derived.good()) return const_cast<char *>(derived.at.obj);

    // ... else, from a public base of the whole object, its one public
    // base of the target type.
    bool from_public = false;
    auto each_source = [&](const place &p, bool way) { from_public |= way && p == src; };
    each_subobject(whole_type, top, *src_type, true, each_source);
    const char *found = nullptr;
    return from_public && find_public_base(whole_type, whole, dst_type, &found) ? const_cast<char *>(found) : nullptr;
}

} // namespace __cxxabiv1
