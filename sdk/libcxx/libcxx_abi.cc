// SPDX-License-Identifier: GPL-3.0-or-later
// libcxx_abi.cc - the members of the standard exception classes that
// libc++ declares out of line and leaves to its ABI library (round eight
// T5): this runtime is that library, but its own headers (include/c++)
// define these inline, so they are defined here, built with libc++'s
// headers into $(OS2_LIBSTDCXX). The std::string constructors hand the
// characters to the const char * ones (stdexcept.cc).
//
// std::exception_ptr and std::nested_exception (round nine T3): libc++
// keeps their out-of-line members in its own library, over the ABI
// library's reference counts, which this runtime's cxa_exception.cc gives.
#include <exception>
#include <new>
#include <stdexcept>
#include <string>
#include <typeinfo>

namespace std {

bad_alloc::bad_alloc() noexcept {}
bad_array_new_length::bad_array_new_length() noexcept {}
bad_cast::bad_cast() noexcept {}
bad_typeid::bad_typeid() noexcept {}

logic_error::logic_error(const string &what) : logic_error(what.c_str()) {}
runtime_error::runtime_error(const string &what) : runtime_error(what.c_str()) {}

} // namespace std

extern "C" {
void __cxa_increment_exception_refcount(void *obj) noexcept;
void __cxa_decrement_exception_refcount(void *obj) noexcept;
void *__cxa_current_primary_exception() noexcept;
void __cxa_rethrow_primary_exception(void *obj);
}

namespace std {

exception_ptr::~exception_ptr() noexcept { __cxa_decrement_exception_refcount(__ptr_); }

exception_ptr::exception_ptr(const exception_ptr &other) noexcept : __ptr_(other.__ptr_)
{
    __cxa_increment_exception_refcount(__ptr_);
}

exception_ptr &exception_ptr::operator=(const exception_ptr &other) noexcept
{
    if (__ptr_ != other.__ptr_) {
        __cxa_increment_exception_refcount(other.__ptr_);
        __cxa_decrement_exception_refcount(__ptr_);
        __ptr_ = other.__ptr_;
    }
    return *this;
}

exception_ptr exception_ptr::__from_native_exception_pointer(void *obj) noexcept
{
    exception_ptr p;
    p.__ptr_ = obj;
    __cxa_increment_exception_refcount(obj);
    return p;
}

exception_ptr current_exception() noexcept
{
    exception_ptr p;
    p.__ptr_ = __cxa_current_primary_exception();
    return p;
}

[[noreturn]] void rethrow_exception(exception_ptr p)
{
    __cxa_rethrow_primary_exception(p.__ptr_);
    // Only a null exception_ptr comes back.
    terminate();
}

nested_exception::nested_exception() noexcept : __ptr_(current_exception()) {}
nested_exception::~nested_exception() noexcept {}

[[noreturn]] void nested_exception::rethrow_nested() const
{
    if (__ptr_ == nullptr) terminate();
    rethrow_exception(__ptr_);
}

} // namespace std
