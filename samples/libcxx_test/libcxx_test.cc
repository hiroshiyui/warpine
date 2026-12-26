// SPDX-License-Identifier: GPL-3.0-or-later
// samples/libcxx_test - LLVM's libc++ as the SDK's standard library (ADR-0103
// addendum, round eight T5), built by clang++ against the pinned release
// with Warpine's configuration: containers, strings, algorithms, smart
// pointers, optional / variant / function, and the standard exceptions
// libc++ throws (std::out_of_range from at(), std::bad_function_call),
// caught by this runtime's unwinder. Round nine T3: std::exception_ptr
// (kept past its handler, rethrown, made by make_exception_ptr, rethrown
// while still handled), nested exceptions, and <cstdio>'s tmpfile /
// fscanf, built by g++ too.
#include <algorithm>
#include <any>
#include <clocale>
#include <cstdio>
#include <exception>
#include <functional>
#include <map>
#include <memory>
#include <numeric>
#include <optional>
#include <stdexcept>
#include <string>
#include <typeinfo>
#include <unordered_map>
#include <utility>
#include <variant>
#include <vector>

static int passed, total;

static void check(const char *what, bool ok)
{
    total++;
    if (ok) passed++;
    std::printf("libcxx_test: %s %s\n", ok ? "ok  " : "FAIL", what);
}

// Counts its destructor's runs: a unique_ptr and a vector free what they hold.
static int ended;
struct Base { virtual ~Base() {} };
struct Derived : Base {};

struct Counted { int v; explicit Counted(int x) : v(x) {} ~Counted() { ended++; } };

// How many Tracked objects are alive: an exception_ptr keeps its object.
static int alive;
struct Tracked {
    int id;
    explicit Tracked(int i) : id(i) { alive++; }
    Tracked(const Tracked &o) : id(o.id) { alive++; }
    ~Tracked() { alive--; }
};

static void exception_pointers()
{
    check("std::current_exception outside a handler is null", !std::current_exception());
    std::exception_ptr kept;
    try { throw Tracked(7); } catch (...) { kept = std::current_exception(); }
    check("an exception_ptr keeps its object past the handler", kept && alive == 1);
    int id = 0;
    const void *first = nullptr, *second = nullptr;
    try { std::rethrow_exception(kept); } catch (const Tracked &t) { id = t.id; first = &t; }
    try { std::rethrow_exception(kept); } catch (const Tracked &t) { second = &t; }
    check("std::rethrow_exception throws the same object again, twice", id == 7 && first && first == second && alive == 1);
    std::exception_ptr copy = kept;
    kept = nullptr;
    check("a copy holds it when the first lets go", copy && alive == 1);
    copy = nullptr;
    check("... and it is destroyed with the last", alive == 0);

    // Rethrown while it is still being handled: the same object in flight
    // twice, through a dependent exception.
    bool nested_same = false;
    try {
        throw Tracked(9);
    } catch (const Tracked &outer) {
        std::exception_ptr p = std::current_exception();
        try { std::rethrow_exception(p); } catch (const Tracked &inner) { nested_same = &inner == &outer; }
    }
    check("std::rethrow_exception inside its own handler, caught again", nested_same && alive == 0);

    std::exception_ptr made = std::make_exception_ptr(std::runtime_error("made"));
    std::string what;
    try { std::rethrow_exception(made); } catch (const std::exception &e) { what = e.what(); }
    check("std::make_exception_ptr, caught by its base", what == "made");

    std::string inner_what;
    try {
        try { throw std::logic_error("inner"); }
        catch (...) { std::throw_with_nested(std::runtime_error("outer")); }
    } catch (const std::runtime_error &e) {
        try { std::rethrow_if_nested(e); } catch (const std::logic_error &inner) { inner_what = inner.what(); }
    }
    check("std::throw_with_nested and std::rethrow_if_nested", inner_what == "inner");
}

static void c_streams()
{
    std::FILE *t = std::tmpfile();
    int n = 0;
    char word[8] = "";
    bool ok = t && std::fprintf(t, "%d %s", 1996, "warp") > 0 && std::fseek(t, 0, SEEK_SET) == 0
              && std::fscanf(t, "%d %7s", &n, word) == 2 && n == 1996 && std::string(word) == "warp";
    if (t) std::fclose(t);
    check("std::tmpfile and std::fscanf through <cstdio>", ok);
}

int main()
{
    std::vector<int> v{5, 3, 9, 1, 7};
    std::sort(v.begin(), v.end());
    check("std::vector and std::sort", v == std::vector<int>({1, 3, 5, 7, 9}));
    check("std::accumulate", std::accumulate(v.begin(), v.end(), 0) == 25);

    std::string s = "OS/2";
    s += " Warp";
    s.insert(0, "IBM ");
    check("std::string append, insert and find", s == "IBM OS/2 Warp" && s.find("Warp") == 9);
    check("std::to_string", std::to_string(1996) == "1996");

    std::map<std::string, int> m{{"three", 3}, {"one", 1}};
    m["two"] = 2;
    check("std::map ordered by key", m.size() == 3 && m.begin()->first == "one" && m["two"] == 2);

    ended = 0;
    {
        auto p = std::make_unique<Counted>(4);
        std::vector<std::unique_ptr<Counted>> owned;
        owned.push_back(std::move(p));
        owned.push_back(std::make_unique<Counted>(5));
        check("std::unique_ptr moved into a vector", !p && owned[1]->v == 5);
    }
    check("their objects destroyed with the vector", ended == 2);

    std::optional<int> none, some = 42;
    std::variant<int, std::string> var = std::string("variant");
    check("std::optional and std::variant", !none && *some == 42 && std::get<std::string>(var) == "variant");

    std::function<int(int)> twice = [](int x) { return 2 * x; };
    check("std::function", twice(21) == 42);

    const char *what = "";
    try {
        (void)v.at(10);
    } catch (const std::out_of_range &e) {
        what = e.what();
    }
    check("std::out_of_range from at(), caught", what[0] != '\0');

    bool caught = false;
    try {
        std::function<void()> empty;
        empty();
    } catch (const std::bad_function_call &) {
        caught = true;
    }
    check("std::bad_function_call from an empty function, caught", caught);

    bool through = false;
    try {
        std::function<void()> thrower = [] { throw std::runtime_error("through std::function"); };
        thrower();
    } catch (const std::exception &e) {
        through = std::string(e.what()) == "through std::function";
    }
    check("an exception thrown through std::function, caught by its base", through);

    std::string message;
    try {
        throw std::runtime_error(std::string("from a ") + "std::string");
    } catch (const std::runtime_error &e) {
        message = e.what();
    }
    check("std::runtime_error made from a std::string", message == "from a std::string");

    std::unordered_map<std::string, int> hashed;
    for (int i = 0; i < 100; i++) hashed[std::to_string(i)] = i * i;
    check("std::unordered_map grows through its primes", hashed.size() == 100 && hashed["42"] == 1764);

    bool cast_failed = false;
    Base base;
    try {
        (void)dynamic_cast<Derived &>(base);
    } catch (const std::bad_cast &) {
        cast_failed = true;
    }
    check("std::bad_cast from a failed dynamic_cast, caught", cast_failed);

    ended = 0;
    std::weak_ptr<Counted> weak;
    {
        std::shared_ptr<Counted> one = std::make_shared<Counted>(6), two = one;
        weak = two;
        one.reset();
        check("std::shared_ptr shared, std::weak_ptr locked", ended == 0 && two.use_count() == 1 && weak.lock()->v == 6);
    }
    check("... its object destroyed with the last", ended == 1 && weak.expired() && !weak.lock());

    int thrown = 0;
    try { (void)none.value(); } catch (const std::bad_optional_access &) { thrown++; }
    try { (void)std::get<int>(var); } catch (const std::bad_variant_access &) { thrown++; }
    std::any any = 7;
    try { (void)std::any_cast<std::string>(any); } catch (const std::bad_any_cast &) { thrown++; }
    check("an empty optional, a wrong variant and a wrong any cast thrown and caught",
          thrown == 3 && std::any_cast<int>(any) == 7);

    exception_pointers();
    c_streams();
    check("<clocale>", *std::localeconv()->decimal_point == '.' && *std::setlocale(LC_ALL, nullptr) == 'C');

    std::printf("libcxx_test: done %d/%d\n", passed, total);
    return passed == total ? 0 : 1;
}
