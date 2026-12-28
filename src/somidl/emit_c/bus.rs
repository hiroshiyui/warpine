// SPDX-License-Identifier: GPL-3.0-or-later
//
// somidl's `bus` emitter (ADR-0166, step 3): `<stem>_bus.h`, a header of
// inline C functions that carry an interface's operations over the
// session's message bus.
//
// - **Proxies:** `<Class>_BusCall_<op>( hbus, destination, path, timeout,
//   in arguments…, &result )` packs the `in` arguments into one struct
//   `any` (its TypeCode named after the operation, a member per
//   argument), calls `WrpBusCall`, checks that the reply has the
//   operation's result type (`TypeCode_equal`) and hands it over: a
//   string, sequence or struct result is the caller's, freed with
//   `SOMFree` as CORBA's C mapping has it.
// - **Signals:** a `oneway` operation is a signal: `<Class>_BusEmit_<op>(
//   hbus, path, in arguments…)` sends it, `<Class>_BusEmitTo_<op>( hbus,
//   destination, path, in arguments…)` to one client alone (ADR-0171
//   addendum), `<Class>_BusSubscribe( hbus, sender )` hears the
//   interface's signals.
// - **Skeleton:** `<Class>_BusDispatch( hbus, &msg, &args, object )` takes
//   what `WrpBusGetMessage` gave: a call of the interface runs the method on
//   the SOM object and is answered (an exception as the error named by
//   its id with `.` for `::`, its text the id; arguments
//   of another type as `org.warpine.Error.InvalidArgs`; another member as
//   `org.warpine.Error.UnknownMethod`), a signal runs the `oneway`
//   method; it frees the arguments, and the result the method returned
//   (with `WrpBusFreeAny`). FALSE, and nothing freed, for a message of
//   another interface.
//
// `-s xbus` writes the same as `<stem>_bus.xh` for C++ over the `xh`
// bindings: the skeleton calls the object's member functions, and a proxy
// class `<Class>_BusProxy( hbus, destination, path, timeout )` has a
// member per call, each the `_BusCall_` function without the first four
// arguments.
//
// The interface's bus name is its scoped name with `.` for `::`
// (`module org { module example { interface Calc` is
// `org.example.Calc`), or the class modifier `businterface`. The bus
// carries the types `types.rs` knows: the integers, `float`, `double`,
// `char`, `boolean`, `octet`, `string`, sequences, structs and enums;
// operations with `out` / `inout` parameters or other types are refused,
// unless the implementation section marks them `nobus`. Warpine's own
// design (unverified).

use super::*;

/// The interface's name on the bus.
fn bus_interface(c: &Class, som_name: &str) -> Res<String> {
    let name = match class_modifier(c.i, "businterface") {
        Some(v) => modifier_text(v),
        None => som_name.replace("::", "."),
    };
    let ok = name.len() <= 255 && name.split('.').count() >= 2
        && name.split('.').all(is_c_identifier);
    if !ok {
        return Err(format!("interface {}: the bus interface {name:?} needs two or more dot-separated names \
                            (put it in a module, or give businterface = \"org.example.Name\")", c.i.name));
    }
    Ok(name)
}

/// Every type declared anywhere in `defs`, by its simple name.
fn type_decls(defs: &[Definition]) -> HashMap<String, TypeDecl> {
    fn walk(defs: &[Definition], out: &mut HashMap<String, TypeDecl>) {
        for d in defs {
            match d {
                Definition::Module { defs, .. } => walk(defs, out),
                Definition::Type(t, _) => add(t, out),
                Definition::Interface(i) => {
                    for it in &i.items {
                        if let InterfaceItem::Type(t) = it { add(t, out); }
                    }
                }
                Definition::Forward(_) => {}
            }
        }
    }
    fn add(t: &TypeDecl, out: &mut HashMap<String, TypeDecl>) {
        match t {
            TypeDecl::Typedef(m) => {
                for n in &m.names {
                    // An array typedef is not a bus type: keep its
                    // dimensions so it is refused.
                    out.insert(n.name.clone(), TypeDecl::Typedef(Member { ty: m.ty.clone(), names: vec![n.clone()] }));
                }
            }
            other => for n in type_decl_names(other) { out.insert(n.to_string(), other.clone()); },
        }
    }
    let mut out = HashMap::new();
    walk(defs, &mut out);
    out
}

struct Bus<'e, 'a> {
    e: &'e Emitter<'a>,
    decls: HashMap<String, TypeDecl>,
    /// C++ (`xbus`): the skeleton calls member functions, and a proxy
    /// class follows the functions.
    cpp: bool,
}

impl Bus<'_, '_> {
    /// A C expression making the TypeCode of `t` (free it with
    /// `TypeCode_free`; the constants are not freed).
    fn tc(&self, t: &Type, what: &str, level: u32) -> Res<String> {
        if level > 32 { return Err(format!("{what}: the type nests too deeply for the bus")); }
        Ok(match t {
            Type::Void => "TC_void".into(),
            Type::Short => "TC_short".into(),
            Type::Long => "TC_long".into(),
            Type::UShort => "TC_ushort".into(),
            Type::ULong => "TC_ulong".into(),
            Type::Float => "TC_float".into(),
            Type::Double => "TC_double".into(),
            Type::Char => "TC_char".into(),
            Type::Boolean => "TC_boolean".into(),
            Type::Octet => "TC_octet".into(),
            Type::String(None) => "TC_string".into(),
            Type::String(Some(n)) => format!("TypeCodeNew( tk_string, {n}L )"),
            Type::Sequence(e, bound) => format!("TypeCodeNew( tk_sequence, {}, {}L )", self.tc(e, what, level + 1)?, bound.unwrap_or(0)),
            Type::Any => return Err(format!("{what}: any does not travel on the bus")),
            Type::Pointer(_) => return Err(format!("{what}: a pointer does not travel on the bus")),
            Type::Named(n) => {
                let last = n.parts.last().cloned().unwrap_or_default();
                match self.decls.get(&last) {
                    Some(TypeDecl::Typedef(m)) if m.names.iter().all(|d| d.dims.is_empty()) => self.tc(&m.ty, what, level + 1)?,
                    Some(TypeDecl::Struct { name, members }) => {
                        let mut s = format!("TypeCodeNew( tk_struct, {}", c_string_literal(name));
                        for m in members {
                            for d in &m.names {
                                if !d.dims.is_empty() { return Err(format!("{what}: {name}.{}: arrays do not travel on the bus", d.name)); }
                                let _ = write!(s, ", {}, {}", c_string_literal(&d.name), self.tc(&m.ty, what, level + 1)?);
                            }
                        }
                        s.push_str(", NULL )");
                        s
                    }
                    Some(TypeDecl::Enum { name, items }) => {
                        let mut s = format!("TypeCodeNew( tk_enum, {}", c_string_literal(name));
                        for it in items { let _ = write!(s, ", {}", c_string_literal(it)); }
                        s.push_str(", NULL )");
                        s
                    }
                    _ => return Err(format!("{what}: {n} does not travel on the bus (objects, unions, arrays and exceptions do not)")),
                }
            }
        })
    }

    /// The bus functions of class `c`.
    fn class(&self, c: &Class, out: &mut String) -> Res<()> {
        let n = &c.name;
        let iface = bus_interface(c, &self.e.som_name(&c.i.name))?;
        let _ = writeln!(out, "/* ---- {n} on the bus: {iface} ---- */");
        let _ = writeln!(out, "#define {n}_BUS_INTERFACE {}\n", c_string_literal(&iface));
        let ops: Vec<&Operation> = c.i.items.iter().filter_map(|it| match it {
            InterfaceItem::Operation(op) if !member_modifiers(c.i, &op.name).contains(&"nobus") => Some(op),
            _ => None,
        }).collect();
        for op in &ops { self.args(c, op, out)?; }
        for op in &ops {
            if op.oneway { self.emit_fn(c, op, out)?; } else { self.proxy(c, op, out)?; }
        }
        if ops.iter().any(|o| o.oneway) {
            let _ = writeln!(out, "/* Hear {iface}'s signals from sender (NULL: from anyone). */");
            let _ = writeln!(out, "static __inline__ APIRET {n}_BusSubscribe( HBUS hbus, PCSZ pszSender )\n{{\n    \
                                   return WrpBusSubscribe( hbus, pszSender, {n}_BUS_INTERFACE, NULL );\n}}\n");
        }
        self.dispatch(c, &ops, out)?;
        if self.cpp { self.proxy_class(c, &ops, out)?; }
        Ok(())
    }

    /// C++: a class holding a call's first four arguments, a member per call.
    fn proxy_class(&self, c: &Class, ops: &[&Operation], out: &mut String) -> Res<()> {
        let n = &c.name;
        let _ = writeln!(out, "/* {n}'s calls on one object of the bus (C++). */
class {n}_BusProxy {{
    HBUS  hbus;
    PCSZ  pszDestination;
    PCSZ  pszPath;
    ULONG ulTimeout;
public:");
        let _ = writeln!(out, "    {n}_BusProxy( HBUS h, PCSZ destination, PCSZ path, ULONG timeout = 0 )
        : hbus( h ), pszDestination( destination ), pszPath( path ), ulTimeout( timeout ) {{}}");
        for op in ops.iter().filter(|o| !o.oneway) {
            let mut formal: Vec<String> = op.params.iter().map(|p| self.e.c_param(p)).collect::<Res<_>>()?;
            let mut actual: Vec<String> = op.params.iter().map(|p| p.name.clone()).collect();
            if op.ret != Type::Void {
                formal.push(format!("{}*pResult", spaced(&self.e.c_type(&op.ret)?)));
                actual.push("pResult".into());
            }
            let actual: String = actual.iter().map(|a| format!(", {a}")).collect();
            let _ = writeln!(out, "    APIRET {}( {} ) {{ return {n}_BusCall_{}( hbus, pszDestination, pszPath, ulTimeout{actual} ); }}",
                             op.name, if formal.is_empty() { "void".to_string() } else { formal.join(", ") }, op.name);
        }
        let _ = writeln!(out, "}};
");
        Ok(())
    }

    /// The struct and TypeCode of an operation's `in` arguments.
    fn args(&self, c: &Class, op: &Operation, out: &mut String) -> Res<()> {
        let n = &c.name;
        let what = format!("{}::{}", c.i.name, op.name);
        if let Some(p) = op.params.iter().find(|p| p.dir != Direction::In) {
            return Err(format!("{what}: {} is not an in parameter: only in parameters travel on the bus (or mark it nobus)", p.name));
        }
        if op.oneway && op.ret != Type::Void { return Err(format!("{what}: a oneway operation returns nothing")); }
        let _ = self.tc(&op.ret, &what, 0)?;
        if op.params.is_empty() { return Ok(()); }
        let _ = writeln!(out, "typedef struct {{");
        for p in &op.params { let _ = writeln!(out, "    {}{};", spaced(&self.e.c_type(&p.ty)?), p.name); }
        let _ = writeln!(out, "}} {n}_{}_BusArgs;", op.name);
        let mut tc = format!("TypeCodeNew( tk_struct, {}", c_string_literal(&op.name));
        for p in &op.params { let _ = write!(tc, ", {}, {}", c_string_literal(&p.name), self.tc(&p.ty, &what, 0)?); }
        let _ = writeln!(out, "static __inline__ TypeCode {n}_{}_BusArgsTC( void )\n{{\n    return {tc}, NULL );\n}}\n", op.name);
        Ok(())
    }

    /// The parameters after the fixed ones, and the code filling `in`.
    fn packing(&self, c: &Class, op: &Operation) -> Res<(String, String)> {
        let mut formal = String::new();
        let mut fill = String::new();
        for p in &op.params {
            let _ = write!(formal, ", {}", self.e.c_param(p)?);
            let _ = writeln!(fill, "    in.{0} = {0};", p.name);
        }
        if !op.params.is_empty() {
            fill = format!("    {}_{}_BusArgs in;\n    any args;\n{fill}    args._type = {0}_{1}_BusArgsTC();\n    args._value = &in;\n",
                           c.name, op.name);
        }
        Ok((formal, fill))
    }

    fn proxy(&self, c: &Class, op: &Operation, out: &mut String) -> Res<()> {
        let n = &c.name;
        let what = format!("{}::{}", c.i.name, op.name);
        let (formal, fill) = self.packing(c, op)?;
        let ret = self.e.c_type(&op.ret)?;
        let result = if op.ret == Type::Void { String::new() } else { format!(", {}*pResult", spaced(&ret)) };
        let args = if op.params.is_empty() { "NULL" } else { "&args" };
        let _ = writeln!(out, "/* {what} in the process owning pszDestination; ulTimeout 0: 5 s. */");
        let _ = writeln!(out, "static __inline__ APIRET {n}_BusCall_{}( HBUS hbus, PCSZ pszDestination, PCSZ pszPath, ULONG ulTimeout{formal}{result} )\n{{",
                         op.name);
        let _ = writeln!(out, "    any      reply;\n    TypeCode want;\n    APIRET   rc;\n{fill}    rc = WrpBusCall( hbus, pszDestination, pszPath, {n}_BUS_INTERFACE, {}, {args}, &reply, ulTimeout, NULL, 0 );",
                         c_string_literal(&op.name));
        if !op.params.is_empty() { let _ = writeln!(out, "    TypeCode_free( args._type, NULL );"); }
        let _ = writeln!(out, "    if( rc != NO_ERROR ) return rc;\n    want = {};\n    if( !TypeCode_equal( reply._type, NULL, want ) ) rc = ERROR_INVALID_DATA;\n    TypeCode_free( want, NULL );",
                         self.tc(&op.ret, &what, 0)?);
        if op.ret == Type::Void {
            let _ = writeln!(out, "    WrpBusFreeAny( &reply );\n    return rc;\n}}\n");
        } else {
            let _ = writeln!(out, "    if( rc != NO_ERROR || pResult == NULL ) {{\n        WrpBusFreeAny( &reply );\n        return rc;\n    }}");
            let _ = writeln!(out, "    *pResult = *( {}* )reply._value;\n    SOMFree( reply._value );\n    TypeCode_free( reply._type, NULL );\n    return NO_ERROR;\n}}\n",
                             spaced(&ret));
        }
        Ok(())
    }

    fn emit_fn(&self, c: &Class, op: &Operation, out: &mut String) -> Res<()> {
        let n = &c.name;
        let (formal, fill) = self.packing(c, op)?;
        let args = if op.params.is_empty() { "NULL" } else { "&args" };
        let _ = writeln!(out, "/* Signal {}::{} from object pszPath to its subscribers. */", c.i.name, op.name);
        let _ = writeln!(out, "static __inline__ APIRET {n}_BusEmit_{}( HBUS hbus, PCSZ pszPath{formal} )\n{{\n    APIRET rc;\n{fill}    rc = WrpBusEmit( hbus, pszPath, {n}_BUS_INTERFACE, {}, {args} );",
                         op.name, c_string_literal(&op.name));
        if !op.params.is_empty() { let _ = writeln!(out, "    TypeCode_free( args._type, NULL );"); }
        let _ = writeln!(out, "    return rc;\n}}\n");
        let _ = writeln!(out, "/* Signal {}::{} from object pszPath to the client owning pszDestination\n * alone, if it subscribes. */",
                         c.i.name, op.name);
        let _ = writeln!(out, "static __inline__ APIRET {n}_BusEmitTo_{}( HBUS hbus, PCSZ pszDestination, PCSZ pszPath{formal} )\n{{\n    APIRET rc;\n{fill}    rc = WrpBusEmitTo( hbus, pszDestination, pszPath, {n}_BUS_INTERFACE, {}, {args} );",
                         op.name, c_string_literal(&op.name));
        if !op.params.is_empty() { let _ = writeln!(out, "    TypeCode_free( args._type, NULL );"); }
        let _ = writeln!(out, "    return rc;\n}}\n");
        Ok(())
    }

    fn dispatch(&self, c: &Class, ops: &[&Operation], out: &mut String) -> Res<()> {
        let n = &c.name;
        let ev = if c.oidl { "" } else { ", &ev" };
        let _ = writeln!(out, "/* Carry out a call or signal of {n}_BUS_INTERFACE that WrpBusGetMessage gave\n * \
                               (pMsg, pArgs) on somSelf, answering a call; pArgs is freed. FALSE, and\n * \
                               nothing freed, for a message of another interface. */");
        let _ = writeln!(out, "static __inline__ BOOL {n}_BusDispatch( HBUS hbus, PWRPBUSMESSAGE pMsg, any *pArgs, {n} *somSelf )\n{{");
        let _ = writeln!(out, "    Environment ev;\n    TypeCode    want = NULL;\n    any         res;\n    BOOL        call = pMsg->ulKind == WRPBUS_CALL;\n    BOOL        fits;");
        let _ = writeln!(out, "    if( strcmp( pMsg->szInterface, {n}_BUS_INTERFACE ) != 0 ) return FALSE;\n    SOM_InitEnvironment( &ev );\n    res._type = NULL;\n    res._value = NULL;");
        let _ = writeln!(out, "    if( 0 ) {{");
        for op in ops {
            let kind = if op.oneway { "!call" } else { "call" };
            let _ = writeln!(out, "    }} else if( {kind} && strcmp( pMsg->szMember, {} ) == 0 ) {{", c_string_literal(&op.name));
            let args: String = op.params.iter().map(|p| format!(", in->{}", p.name)).collect();
            if op.params.is_empty() {
                let _ = writeln!(out, "        fits = TypeCode_kind( pArgs->_type, NULL ) == tk_void || TypeCode_kind( pArgs->_type, NULL ) == tk_null;");
            } else {
                let _ = writeln!(out, "        want = {n}_{}_BusArgsTC();\n        fits = TypeCode_equal( pArgs->_type, NULL, want );", op.name);
            }
            let _ = writeln!(out, "        if( fits ) {{");
            if !op.params.is_empty() { let _ = writeln!(out, "            {n}_{}_BusArgs *in = ( {n}_{}_BusArgs * )pArgs->_value;", op.name, op.name); }
            // C: the method's macro; C++: the member function.
            let invoke = if self.cpp {
                let list: Vec<String> = (if c.oidl { None } else { Some("&ev".to_string()) }).into_iter()
                    .chain(op.params.iter().map(|p| format!("in->{}", p.name))).collect();
                format!("somSelf->{}( {} )", op.name, list.join(", "))
            } else {
                format!("{n}_{}( somSelf{ev}{args} )", op.name)
            };
            if op.ret == Type::Void {
                let _ = writeln!(out, "            {invoke};");
            } else {
                let ret = self.e.c_type(&op.ret)?;
                let _ = writeln!(out, "            {} r = {invoke};", ret);
                let _ = writeln!(out, "            if( ev._major == NO_EXCEPTION ) {{");
                // The result is the skeleton's to free (CORBA's C mapping):
                // boxed, so WrpBusFreeAny frees it all after the reply.
                let _ = writeln!(out, "                res._value = SOMMalloc( sizeof( r ) );\n                if( res._value ) *( {}* )res._value = r;", spaced(&ret));
                let _ = writeln!(out, "                res._type = {};\n            }}", self.tc(&op.ret, &op.name, 0)?);
            }
            let _ = writeln!(out, "        }}");
            if !op.oneway {
                let _ = writeln!(out, "        if( !fits ) WrpBusReplyError( hbus, pMsg->ulCall, \"org.warpine.Error.InvalidArgs\", pMsg->szMember );");
                let _ = writeln!(out, "        else if( ev._major != NO_EXCEPTION ) WrpBusReplyException( hbus, pMsg->ulCall, &ev );");
                if op.ret == Type::Void {
                    let _ = writeln!(out, "        else WrpBusReply( hbus, pMsg->ulCall, NULL );");
                } else {
                    let _ = writeln!(out, "        else if( res._value == NULL ) WrpBusReplyError( hbus, pMsg->ulCall, \"org.warpine.Error.NoMemory\", pMsg->szMember );");
                    let _ = writeln!(out, "        else WrpBusReply( hbus, pMsg->ulCall, &res );");
                }
            }
        }
        let _ = writeln!(out, "    }} else if( call ) {{\n        WrpBusReplyError( hbus, pMsg->ulCall, \"org.warpine.Error.UnknownMethod\", pMsg->szMember );\n    }}");
        let _ = writeln!(out, "    if( want ) TypeCode_free( want, NULL );\n    if( res._type ) WrpBusFreeAny( &res );\n    SOM_UninitEnvironment( &ev );\n    WrpBusFreeAny( pArgs );\n    return TRUE;\n}}\n");
        Ok(())
    }
}

/// Answer a call with the exception in `ev`: its id with `.` for `::` as
/// the error's name (`org::warpine::Shell::Denied` is
/// `org.warpine.Shell.Denied`), the id as its text; an id that makes no
/// bus name (one part, other characters) is `org.warpine.Error.Exception`.
/// Once per program, whichever header comes first.
const REPLY_EXCEPTION: &str = "#ifndef WRPBUS_REPLY_EXCEPTION
#define WRPBUS_REPLY_EXCEPTION
static __inline__ APIRET WrpBusReplyException( HBUS hbus, ULONG ulCall, Environment *ev )
{
    char        name[ WRPBUS_NAME_SIZE ];
    const char *id = somExceptionId( ev );
    size_t      n = 0;
    int         dots = 0, fits = id != NULL;
    for( ; fits && *id; id++ ) {
        if( n + 2 >= sizeof( name ) ) fits = 0;
        else if( id[ 0 ] == ':' && id[ 1 ] == ':' ) { name[ n++ ] = '.'; dots++; id++; }
        else if( ( *id >= 'a' && *id <= 'z' ) || ( *id >= 'A' && *id <= 'Z' ) || ( *id >= '0' && *id <= '9' ) || *id == '_' ) name[ n++ ] = *id;
        else fits = 0;
    }
    name[ n ] = '\\0';
    return WrpBusReplyError( hbus, ulCall, fits && dots ? name : \"org.warpine.Error.Exception\", somExceptionId( ev ) );
}
#endif

";

/// `<stem>_bus.h` for the classes of the main file, or `<stem>_bus.xh`
/// over the C++ bindings when `cpp`.
pub(super) fn emit(e: &Emitter, defs: &[Definition], classes: &[Class], stem: &str, cpp: bool) -> Res<Output> {
    let b = Bus { e, decls: type_decls(defs), cpp };
    let g = guard(stem);
    let (ext, usage) = if cpp { ("xh", "xh") } else { ("h", "h") };
    let mut out = format!("/* {stem}_bus.{ext}: generated by somidl from {stem}.idl (ADR-0166); do not edit. */\n");
    let _ = writeln!(out, "#ifndef SOM_{g}_bus_{ext}\n#define SOM_{g}_bus_{ext}\n\n#include <os2.h>\n#include <string.h>\n#include \"{stem}.{usage}\"\n");
    out.push_str(REPLY_EXCEPTION);
    for c in classes { b.class(c, &mut out)?; }
    out.push_str("#endif\n");
    Ok(Output { name: format!("{stem}_bus.{ext}"), text: out })
}
