// SPDX-License-Identifier: GPL-3.0-or-later
// libcxx_abi.cc - the members of the standard exception classes that
// libc++ declares out of line and leaves to its ABI library (round eight
// T5): this runtime is that library, but its own headers (include/c++)
// define these inline, so they are defined here, built with libc++'s
// headers into $(OS2_LIBSTDCXX). The std::string constructors hand the
// characters to the const char * ones (stdexcept.cc).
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
