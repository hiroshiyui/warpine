// SPDX-License-Identifier: GPL-3.0-or-later
//
// gen_vulkan — make the graphics process's tables of Vulkan (ADR-0217).
//
// Two sources: `targets/os2api.def` has the calls Warpine offers (module
// VULKAN), Khronos' registry (vendor/vulkan/vk.xml, fetched by
// `vendor/setup_vulkan_headers.sh`) what each is. From them:
//
//   src/gpu/tables.rs     each call's arguments, and each structure's
//                         members that are pointers or handles; what may
//                         extend a structure, out of Vulkan 1.0 to 1.3
//   src/gpu/dispatch.rs   each call on the driver's function, its
//                         arguments of the types it has
//
//   gen_vulkan check    whether both are what the sources give (exit 1 if not)
//   gen_vulkan write    write them
//
// It refuses what the tables cannot say yet (an output with pointers but
// `pNext`, a length computed in a way they have not): such a call needs the
// table types (src/gpu/layout.rs) to grow first, and is never sent wrongly.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::process::ExitCode;

use roxmltree::{Document, Node};

const DEF: &str = "targets/os2api.def";
const REGISTRY: &str = "vendor/vulkan/vk.xml";
const TABLES: &str = "src/gpu/tables.rs";
const DISPATCH: &str = "src/gpu/dispatch.rs";
/// The versions of Vulkan offered.
const FEATURES: &[&str] = &["VK_VERSION_1_0", "VK_VERSION_1_1", "VK_VERSION_1_2", "VK_VERSION_1_3"];
/// Calls the server or the program's side makes by hand (`server.rs`,
/// `loader/vulkan.rs`): their arguments go by the tables all the same.
const BY_HAND: &[&str] = &[
    "vkCreateInstance", "vkDestroyInstance", "vkCreateDevice", "vkDestroyDevice", "vkEnumerateInstanceVersion",
    "vkGetInstanceProcAddr", "vkGetDeviceProcAddr", "vkEnumerateInstanceExtensionProperties", "vkEnumerateInstanceLayerProperties",
    "vkEnumerateDeviceExtensionProperties", "vkEnumerateDeviceLayerProperties", "vkMapMemory", "vkUnmapMemory",
    "vkQueueWaitIdle", "vkDeviceWaitIdle",
    "vkDestroySurfaceKHR", "vkGetPhysicalDeviceSurfaceSupportKHR", "vkGetPhysicalDeviceSurfaceCapabilitiesKHR",
    "vkGetPhysicalDeviceSurfaceFormatsKHR", "vkGetPhysicalDeviceSurfacePresentModesKHR", "vkCreateSwapchainKHR",
    "vkDestroySwapchainKHR", "vkGetSwapchainImagesKHR", "vkAcquireNextImageKHR", "vkQueuePresentKHR",
];
/// Outputs of which a driver may leave parts as they are: they go there too.
const WRITTEN_IN_PART: &[&str] = &["vkGetQueryPoolResults"];
/// Members the driver follows by the value of another one: the structure,
/// the member, and what counts it (`layout::Count`).
const CONDITIONS: &[(&str, &str, &str)] = &[
    ("VkWriteDescriptorSet", "pImageInfo", "When(offset_of!(vk::WriteDescriptorSet, descriptor_type), OF_IMAGES, "),
    ("VkWriteDescriptorSet", "pBufferInfo", "When(offset_of!(vk::WriteDescriptorSet, descriptor_type), OF_BUFFERS, "),
    ("VkWriteDescriptorSet", "pTexelBufferView", "When(offset_of!(vk::WriteDescriptorSet, descriptor_type), OF_TEXELS, "),
    ("VkDescriptorSetLayoutBinding", "pImmutableSamplers", "When(offset_of!(vk::DescriptorSetLayoutBinding, descriptor_type), OF_SAMPLERS, "),
    ("VkFramebufferCreateInfo", "pAttachments", "Unless(offset_of!(vk::FramebufferCreateInfo, flags), vk::FramebufferCreateFlags::IMAGELESS.as_raw(), "),
];
/// Pointers the registry says may be invalid only for extensions that are
/// not offered: one that names nothing is an error.
const NEEDED: &[&str] = &["pStages", "pVertexInputState", "pInputAssemblyState", "pRasterizationState"];
/// Pointers that may be ignored, where only the specification's text says so
/// (a primary command buffer has nothing to inherit).
const IGNORED: &[(&str, &str)] = &[("VkCommandBufferBeginInfo", "pInheritanceInfo")];
/// Outputs in structures that the program's side writes itself.
const BY_HAND_OUTPUTS: &[(&str, &str)] = &[("VkPresentInfoKHR", "pResults")];
/// Calls of Warpine's own extension, which the registry does not have
/// (`vulkan.rs` has their tables).
const OWN: &[&str] = &["vkCreatePMSurfaceWRP"];

type Result<T> = std::result::Result<T, String>;

/// A member of a structure or an argument of a call.
#[derive(Clone, Default)]
struct Field {
    name: String,
    ty: String,
    /// `*`, `**` … after its type.
    stars: usize,
    is_const: bool,
    /// A fixed array (`[4]`).
    array: bool,
    /// The registry's `len`: what counts it, and `null-terminated`.
    len: Vec<String>,
    /// A length computed from another member, as C has it.
    computed: String,
    /// Vulkan ignores it in some cases (the registry's `noautovalidity`).
    loose: bool,
    values: String,
}

#[derive(Default)]
struct Registry {
    structs: BTreeMap<String, Vec<Field>>,
    unions: BTreeSet<String>,
    /// A handle's parent and its `VkObjectType`'s name.
    handles: BTreeMap<String, (String, String)>,
    enums: BTreeSet<String>,
    /// A set of flags: whether it has 64 bits.
    flags: BTreeMap<String, bool>,
    /// What extends a structure.
    extended_by: BTreeMap<String, Vec<String>>,
    calls: BTreeMap<String, (String, Vec<Field>)>,
    /// Structures and calls of the versions offered, and a call's version.
    versions: BTreeMap<String, usize>,
    aliases: BTreeMap<String, String>,
}

/// Whether an element is the desktop API's (not the safety-critical one's).
fn is_vulkan(n: &Node) -> bool { n.attribute("api").is_none_or(|a| a.split(',').any(|a| a == "vulkan")) }

fn child_text<'a>(n: &Node<'a, '_>, tag: &str) -> Option<&'a str> { n.children().find(|c| c.has_tag_name(tag))?.text() }

fn field(n: &Node) -> Result<Field> {
    let text: String = n.children().filter(|c| !c.has_tag_name("comment"))
        .filter_map(|c| c.text()).collect();
    let name = child_text(n, "name").ok_or("a member without a name")?.to_string();
    if text.contains(':') { return Err(format!("{name}: a bit field")); }
    Ok(Field {
        ty: child_text(n, "type").ok_or("a member without a type")?.to_string(),
        stars: text.matches('*').count(),
        is_const: text.trim_start().starts_with("const"),
        array: text.contains('['),
        len: n.attribute("len").map(|l| l.split(',').map(str::to_string).collect()).unwrap_or_default(),
        computed: n.attribute("altlen").unwrap_or_default().to_string(),
        loose: n.attribute("noautovalidity") == Some("true"),
        values: n.attribute("values").unwrap_or_default().to_string(),
        name,
    })
}

fn parse(xml: &str) -> Result<Registry> {
    let doc = Document::parse(xml).map_err(|e| format!("{REGISTRY}: {e}"))?;
    let root = doc.root_element();
    let mut r = Registry::default();
    for t in root.children().filter(|c| c.has_tag_name("types")).flat_map(|t| t.children()).filter(|t| t.has_tag_name("type") && is_vulkan(t)) {
        let name = t.attribute("name").or_else(|| child_text(&t, "name")).unwrap_or_default().to_string();
        if let Some(of) = t.attribute("alias") { r.aliases.insert(name, of.to_string()); continue; }
        match t.attribute("category") {
            Some("struct") => {
                let fields: Result<Vec<Field>> = t.children().filter(|m| m.has_tag_name("member") && is_vulkan(m)).map(|m| field(&m)).collect();
                // What cannot be read is no structure of these tables; one
                // that needs it says so.
                let Ok(fields) = fields else { continue };
                for of in t.attribute("structextends").unwrap_or_default().split(',').filter(|s| !s.is_empty()) {
                    r.extended_by.entry(of.to_string()).or_default().push(name.clone());
                }
                r.structs.insert(name, fields);
            }
            Some("union") => { r.unions.insert(name); }
            Some("handle") => { r.handles.insert(name, (t.attribute("parent").unwrap_or_default().to_string(), t.attribute("objtypeenum").unwrap_or_default().to_string())); }
            Some("enum") => { r.enums.insert(name); }
            Some("bitmask") => { r.flags.insert(name, child_text(&t, "type") == Some("VkFlags64")); }
            _ => {}
        }
    }
    for c in root.children().filter(|c| c.has_tag_name("commands")).flat_map(|c| c.children()).filter(|c| c.has_tag_name("command") && is_vulkan(c)) {
        let Some(proto) = c.children().find(|p| p.has_tag_name("proto")) else { continue };
        let (Some(ret), Some(name)) = (child_text(&proto, "type"), child_text(&proto, "name")) else { continue };
        let params: Result<Vec<Field>> = c.children().filter(|p| p.has_tag_name("param") && is_vulkan(p)).map(|p| field(&p)).collect();
        r.calls.insert(name.to_string(), (ret.to_string(), params?));
    }
    for f in root.children().filter(|f| f.has_tag_name("feature")) {
        let Some(version) = FEATURES.iter().position(|v| f.attribute("name") == Some(v)) else { continue };
        for n in f.descendants().filter(|n| n.has_tag_name("type") || n.has_tag_name("command")) {
            if let Some(name) = n.attribute("name") { r.versions.entry(name.to_string()).or_insert(version); }
        }
    }
    Ok(r)
}

/// `pWaitDstStageMask` as ash names it.
fn snake(name: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = name.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let after_lower = i > 0 && (chars[i - 1].is_lowercase() || chars[i - 1].is_ascii_digit());
        let before_lower = i > 0 && chars[i - 1].is_uppercase() && chars.get(i + 1).is_some_and(|n| n.is_lowercase());
        if c.is_uppercase() && (after_lower || before_lower) { out.push('_'); }
        out.extend(c.to_lowercase());
    }
    out
}

/// `VkSubmitInfo` as ash names it.
fn rust(ty: &str) -> &str { ty.strip_prefix("Vk").unwrap_or(ty) }

/// A table's name for it.
fn table(ty: &str) -> String { snake(rust(ty)).to_uppercase() }

struct Generator<'a> {
    r: &'a Registry,
    /// The structures the calls need, in the order they are found.
    needed: Vec<String>,
}

impl Generator<'_> {
    fn kind(&self, ty: &str) -> Option<String> {
        self.r.handles.get(ty).map(|(_, object)| format!("Kind::{}", object.trim_start_matches("VK_OBJECT_TYPE_")))
    }

    /// Whether a structure's bytes go as they are.
    fn is_plain(&self, ty: &str) -> bool {
        self.r.structs.get(ty).is_none_or(|fields| fields.iter().all(|f| {
            f.stars == 0 && !f.ty.starts_with("PFN_") && f.ty != "VkImageLayout" && !self.r.handles.contains_key(&f.ty) && self.is_plain(&f.ty)
        }))
    }

    /// Whether a structure is one a driver fills in: after `sType` and
    /// `pNext`, plain bytes.
    fn is_filled(&self, ty: &str) -> bool {
        self.r.structs.get(ty).is_some_and(|fields| matches!(&fields[..], [s, next, rest @ ..] if s.name == "sType" && next.name == "pNext"
            && rest.iter().all(|f| f.stars == 0 && !f.ty.starts_with("PFN_") && f.ty != "VkImageLayout" && self.kind(&f.ty).is_none() && self.is_plain(&f.ty))))
    }

    fn need(&mut self, ty: &str) -> String {
        if !self.needed.iter().any(|n| n == ty) { self.needed.push(ty.to_string()); }
        format!("&{}", table(ty))
    }

    /// What an array of `f`'s type is made of (`stars`: what is left of
    /// its pointer once followed).
    fn elem(&mut self, f: &Field) -> Result<String> {
        let refuse = |why: &str| Err(format!("{} {}: {why}", f.ty, f.name));
        if f.len.last().is_some_and(|l| l == "null-terminated") { return Ok("Elem::Text".into()); }
        if f.stars != 1 { return refuse("a pointer to pointers"); }
        if let Some(kind) = self.kind(&f.ty) { return Ok(format!("Elem::Handle({kind})")); }
        if f.ty == "VkImageLayout" { return refuse("an array of layouts"); }
        if self.r.structs.contains_key(&f.ty) && !self.is_plain(&f.ty) { return Ok(format!("Elem::Struct({})", self.need(&f.ty))); }
        Ok(match f.ty.as_str() {
            "void" | "char" | "uint8_t" => "Elem::Bytes(1)".into(),
            "uint32_t" | "int32_t" | "float" => "Elem::Bytes(4)".into(),
            "uint64_t" => "Elem::Bytes(8)".into(),
            "size_t" => "Elem::Bytes(size_of::<usize>())".into(),
            t if t.starts_with("Vk") => format!("Elem::Bytes(size_of::<vk::{}>())", rust(t)),
            _ => return refuse("a type of no known size"),
        })
    }

    fn member(&mut self, of: &str, fields: &[Field], f: &Field) -> Result<Option<String>> {
        let refuse = |why: &str| Err(format!("{of}::{}: {why}", f.name));
        if f.name == "pNext" { return Ok(None); }
        let what = if f.ty.starts_with("PFN_") {
            return refuse("a procedure of the program's");
        } else if f.stars > 0 {
            let sharing = fields.iter().find(|m| m.ty == "VkSharingMode").filter(|_| f.name == "pQueueFamilyIndices");
            // The driver would write there, and nothing brings it back.
            if !f.is_const && !BY_HAND_OUTPUTS.contains(&(of, &f.name)) { return refuse("an output in a structure"); }
            let condition = CONDITIONS.iter().find(|c| (c.0, c.1) == (of, f.name.as_str()));
            let at = |name: &str| format!("offset_of!(vk::{}, {})", rust(of), snake(name));
            let count = match f.len.first().map(String::as_str) {
                Some(l) if let Some((.., when)) = condition => format!("Count::{when}{})", at(l)),
                // (`codeSize / 4`, `(rasterizationSamples + 31) / 32`.)
                _ if let Some(bytes) = f.computed.strip_suffix(" / 4") => format!("Count::Words({})", at(bytes)),
                _ if let Some(bits) = f.computed.strip_prefix('(').and_then(|c| c.strip_suffix(" + 31) / 32")) => format!("Count::Bits({})", at(bits)),
                None | Some("null-terminated") => "Count::One".to_string(),
                Some(l) => match fields.iter().find(|c| c.name == l) {
                    Some(c) if c.ty == "uint32_t" && c.stars == 0 && let Some(mode) = sharing =>
                        format!("Count::Shared(offset_of!(vk::{0}, {1}), offset_of!(vk::{0}, {2}))", rust(of), snake(l), snake(&mode.name)),
                    Some(c) if c.ty == "uint32_t" && c.stars == 0 => format!("Count::U32({})", at(l)),
                    Some(c) if c.ty == "size_t" && c.stars == 0 => format!("Count::Size({})", at(l)),
                    _ => return refuse("a length that is no plain member"),
                },
            };
            let elem = self.elem(f)?;
            let loose = f.loose && condition.is_none() && !NEEDED.contains(&f.name.as_str()) || IGNORED.contains(&(of, &f.name));
            // Of handles that may be anything it must be known when.
            if loose && elem.starts_with("Elem::Handle") && sharing.is_none() { return refuse("handles that may be ignored"); }
            format!("Member::{}({elem}, {count})", if loose && sharing.is_none() { "Loose" } else { "Pointer" })
        } else if let Some(kind) = self.kind(&f.ty) {
            if f.array { return refuse("an array of handles"); }
            format!("Member::{}({kind})", if f.loose { "LooseHandle" } else { "Handle" })
        } else if f.ty == "VkImageLayout" {
            "Member::Layout".into()
        } else if self.r.structs.contains_key(&f.ty) && !self.is_plain(&f.ty) {
            if f.array { return refuse("an array of structures with pointers"); }
            format!("Member::Here({})", self.need(&f.ty))
        } else {
            return Ok(None);
        };
        Ok(Some(format!("(offset_of!(vk::{}, {}), {what})", rust(of), snake(&f.name))))
    }

    /// The table of structure `ty`, or why there can be none.
    fn structure(&mut self, ty: &str) -> Result<String> {
        let fields = self.r.structs.get(ty).ok_or_else(|| format!("{ty}: not in the registry, or with a member that cannot be read"))?.clone();
        let mut members = Vec::new();
        for f in &fields { members.extend(self.member(ty, &fields, f)?); }
        let s_type = match fields.first() {
            Some(f) if f.name == "sType" => format!("Some(vk::StructureType::{})", f.values.trim_start_matches("VK_STRUCTURE_TYPE_")),
            _ => "None".to_string(),
        };
        let mut chain = Vec::new();
        for ext in self.r.extended_by.get(ty).cloned().unwrap_or_default() {
            if !self.r.versions.contains_key(&ext) { continue; }
            // One that cannot be told is left out, as one unknown.
            let before = self.needed.len();
            match self.structure(&ext) {
                Ok(_) => chain.push(self.need(&ext)),
                Err(why) => { self.needed.truncate(before); eprintln!("gen_vulkan: {ty} is not extended by {ext}: {why}"); }
            }
        }
        let list = |v: &[String]| if v.is_empty() { "&[]".into() } else { format!("&[\n        {},\n    ]", v.join(",\n        ")) };
        Ok(format!("static {}: Struct = Struct {{\n    name: \"{ty}\", size: size_of::<vk::{}>(), s_type: {s_type},\n    members: {},\n    chain: {},\n}};\n",
                   table(ty), rust(ty), list(&members), list(&chain)))
    }

    fn param(&mut self, call: &str, params: &[Field], i: usize) -> Result<String> {
        let f = &params[i];
        let refuse = |why: &str| Err(format!("{call}, {}: {why}", f.name));
        // The object a call ends: a device's or an instance's second
        // argument, or itself. `vkFree…` with an array ends that instead.
        let ends = (call.starts_with("vkDestroy") || call.starts_with("vkFree")) && params.iter().all(|p| p.len.is_empty())
            && (i == 1 || params.len() == 2 && i == 0);
        if f.ty == "VkAllocationCallbacks" { return Ok("Param::Nothing".into()); }
        if f.stars == 0 {
            if f.array {
                // (`const float blendConstants[4]`: a pointer, as C passes it.)
                if f.ty != "float" || call != "vkCmdSetBlendConstants" { return refuse("an array of a fixed length"); }
                return Ok("Param::In(Elem::Bytes(16), Many::One)".into());
            }
            if f.ty == "float" { return Ok("Param::Float".into()); }
            return Ok(match self.kind(&f.ty) {
                Some(kind) if ends => format!("Param::Ends({kind})"),
                Some(kind) => format!("Param::Handle({kind})"),
                None if f.ty == "VkImageLayout" => "Param::Layout".into(),
                None => "Param::Value".into(),
            });
        }
        // (Where a mapped memory's address goes: the program's side has it.)
        if f.stars > 1 && f.ty == "void" && BY_HAND.contains(&call) { return Ok("Param::Nothing".into()); }
        let counts = params.iter().any(|p| p.len.first() == Some(&f.name));
        if counts { return Ok(if f.ty == "size_t" { "Param::Size" } else { "Param::Count" }.into()); }
        let many = match f.len.first().map(String::as_str) {
            None | Some("null-terminated") => "Many::One".to_string(),
            Some(l) => {
                let (name, member) = l.split_once("->").map_or((l, None), |(n, m)| (n, Some(m)));
                let Some(c) = params[..i].iter().position(|p| p.name == name) else { return refuse("a length that is no argument before it") };
                match member {
                    Some(m) => format!("Many::Member({c}, offset_of!(vk::{}, {}))", rust(&params[c].ty), snake(m)),
                    None if params[c].stars > 0 => format!("Many::Counted({c})"),
                    None if matches!(params[c].ty.as_str(), "size_t" | "uint64_t" | "VkDeviceSize") => format!("Many::Wide({c})"),
                    None => format!("Many::Argument({c})"),
                }
            }
        };
        let elem = self.elem(f)?;
        if f.is_const {
            // Handles that `vkFree…` ends.
            if call.starts_with("vkFree") && let Some(kind) = self.kind(&f.ty) { return Ok(format!("Param::EndsMany({kind}, {many})")); }
            return Ok(format!("Param::In({elem}, {many})"));
        }
        if elem.starts_with("Elem::Struct") {
            let extended = self.r.extended_by.get(&f.ty).into_iter().flatten().filter(|e| self.r.versions.contains_key(*e));
            if !self.is_filled(&f.ty) || !extended.into_iter().all(|e| self.is_filled(e)) { return refuse("an output with pointers"); }
            return Ok(format!("Param::Fill(&{}, {many})", table(&f.ty)));
        }
        let out = if WRITTEN_IN_PART.contains(&call) { "Over" } else { "Out" };
        Ok(format!("Param::{out}({elem}, {many})"))
    }

    /// Argument `i` of a driver's function, of the type it has.
    fn argument(&self, f: &Field, i: usize) -> String {
        if f.ty == "VkAllocationCallbacks" { return "null()".into(); }
        if f.stars > 0 || f.array { return format!("{}(a[{i}])", if f.is_const { "from" } else { "to" }); }
        if self.r.handles.contains_key(&f.ty) { return format!("vk::{}::from_raw(a[{i}])", rust(&f.ty)); }
        // One flag is of the flags' type there.
        if f.ty.ends_with("FlagBits") { return format!("vk::{}::from_raw(a[{i}] as u32)", rust(&f.ty.replace("FlagBits", "Flags"))); }
        if self.r.enums.contains(&f.ty) { return format!("vk::{}::from_raw(a[{i}] as i32)", rust(&f.ty)); }
        match self.r.flags.get(&f.ty) {
            Some(true) => return format!("vk::{}::from_raw(a[{i}])", rust(&f.ty)),
            Some(false) => return format!("vk::{}::from_raw(a[{i}] as u32)", rust(&f.ty)),
            None => {}
        }
        match f.ty.as_str() {
            "int32_t" => format!("a[{i}] as i32"),
            "float" => format!("f32::from_bits(a[{i}] as u32)"),
            "size_t" => format!("a[{i}] as usize"),
            "uint64_t" | "VkDeviceSize" | "VkDeviceAddress" => format!("a[{i}]"),
            _ => format!("a[{i}] as u32"),
        }
    }
}

/// The calls of the def's VULKAN module.
fn offered(def: &str) -> Result<Vec<(u32, String)>> {
    def.lines().filter_map(|l| l.strip_prefix("VULKAN.")).map(|l| {
        let mut words = l.split_whitespace();
        let ordinal = words.next().and_then(|o| o.parse().ok()).ok_or_else(|| format!("{DEF}: VULKAN.{l}"))?;
        Ok((ordinal, words.next().ok_or_else(|| format!("{DEF}: VULKAN.{l}"))?.to_string()))
    }).filter(|c| !matches!(c, Ok((_, name)) if OWN.contains(&name.as_str()))).collect()
}

const HEADER: &str = "// SPDX-License-Identifier: GPL-3.0-or-later
// Generated by gen_vulkan from targets/os2api.def and Khronos' Vulkan
// registry 1.3.281 (Copyright 2015-2024 The Khronos Group Inc., Apache-2.0
// OR MIT): do not edit, run `cargo run --bin gen_vulkan -- write`.
";

fn generate(def: &str, xml: &str) -> Result<(String, String)> {
    let r = parse(xml)?;
    let mut g = Generator { r: &r, needed: Vec::new() };
    let mut calls = String::new();
    let (mut instance, mut ends) = (String::new(), String::new());
    for (ordinal, name) in offered(def)? {
        let (ret, params) = r.calls.get(&name).ok_or_else(|| format!("{name}: not in the registry"))?;
        let mut list = Vec::new();
        for i in 0..params.len() { list.push(g.param(&name, params, i)?); }
        let result = match ret.as_str() { "void" => "Nothing", "VkResult" => "Result", _ => "Value" };
        writeln!(calls, "    Call {{ ordinal: {ordinal}, name: \"{name}\", ret: Ret::{result}, params: &[{}] }},", list.join(", ")).unwrap();
        if BY_HAND.contains(&name.as_str()) { continue; }
        let Some(&version) = r.versions.get(&name) else { return Err(format!("{name}: of no version offered: made by hand?")) };
        let of = if matches!(params[0].ty.as_str(), "VkInstance" | "VkPhysicalDevice") { "instance" } else { "device" };
        let args: Vec<String> = params.iter().enumerate().map(|(i, f)| g.argument(f, i)).collect();
        let after = match result { "Result" => ".as_raw() as i64 as u64", _ => "" };
        let run = format!("(f.{of}?.fp_v1_{version}().{})({}){after}", snake(name.trim_start_matches("vk")), args.join(", "));
        writeln!(instance, "            {ordinal} => {},", if result == "Nothing" { format!("{{ {run}; 0 }}") } else { run }).unwrap();
        // What ends one object of a device or an instance.
        if params.len() == 3 && (name.starts_with("vkDestroy") || name == "vkFreeMemory") && let Some(kind) = g.kind(&params[1].ty) {
            writeln!(ends, "        {kind} => {ordinal},").unwrap();
        }
    }
    let mut structs = BTreeMap::new();
    let mut i = 0;
    while i < g.needed.len() {
        let ty = g.needed[i].clone();
        let text = g.structure(&ty)?;
        structs.insert(ty, text);
        i += 1;
    }
    let mut parents = String::new();
    for (parent, object) in r.handles.values() {
        let Some((_, of)) = r.handles.get(parent) else { continue };
        let short = |o: &str| o.trim_start_matches("VK_OBJECT_TYPE_").to_string();
        if !calls.contains(&format!("Kind::{})", short(object))) && !calls.contains(&format!("Kind::{},", short(object))) { continue; }
        let line = format!("        Kind::{} => Kind::{},\n", short(object), short(of));
        if !parents.contains(&line) { parents.push_str(&line); }
    }
    let tables = format!("{HEADER}
//! What the calls of `VULKAN` pass (`layout.rs` says how it is read).

use std::mem::offset_of;

use ash::vk;

use super::layout::{{Call, Count, Elem, Kind, Many, Member, Param, Ret, Struct, OF_BUFFERS, OF_IMAGES, OF_SAMPLERS, OF_TEXELS}};

/// The calls, by ordinal.
pub static CALLS: &[Call] = &[
{calls}];

/// The kind of object that one of `kind` belongs to.
pub fn parent(kind: Kind) -> Option<Kind> {{
    Some(match kind {{
{parents}        _ => return None,
    }})
}}

{}", structs.into_values().collect::<Vec<_>>().join("\n"));
    let dispatch = format!("{HEADER}
//! Each call of `VULKAN` on the driver's function.

use std::ptr::null;

use ash::vk::{{self, Handle}};

use super::layout::Kind;

/// The functions of a call's instance or device.
#[derive(Clone, Copy, Default)]
pub struct Functions<'a> {{
    pub instance: Option<&'a ash::Instance>,
    pub device: Option<&'a ash::Device>,
}}

fn from<T>(address: u64) -> *const T {{ std::ptr::with_exposed_provenance(address as usize) }}
fn to<T>(address: u64) -> *mut T {{ std::ptr::with_exposed_provenance_mut(address as usize) }}

/// Call `ordinal` with the arguments `a`: its `VkResult`, sign-extended, or
/// 0. `None`: it is made by hand, or `f` lacks what it needs.
///
/// # Safety
///
/// `a` is what `layout::rebuild` made of a message for that call, with
/// handles of the driver's that live and belong to `f`.
#[allow(clippy::unnecessary_cast)]
pub unsafe fn run(ordinal: u32, f: Functions, a: &[u64]) -> Option<u64> {{
    // SAFETY: the caller's word: every pointer is into memory of `rebuild`'s
    // with as many elements as the call takes, and every handle lives.
    Some(unsafe {{
        match ordinal {{
{instance}            _ => return None,
        }}
    }})
}}

/// The call that ends an object of `kind`: its owner, the object and the
/// allocator are its arguments.
pub fn ender(kind: Kind) -> Option<u32> {{
    Some(match kind {{
{ends}        _ => return None,
    }})
}}
");
    Ok((tables, dispatch))
}

fn read(path: &str) -> Result<String> { std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}")) }

fn main() -> ExitCode {
    let mode = std::env::args().nth(1).unwrap_or_default();
    if !matches!(mode.as_str(), "check" | "write") {
        eprintln!("usage: gen_vulkan check|write");
        return ExitCode::from(2);
    }
    if !std::path::Path::new(REGISTRY).exists() && mode == "check" {
        println!("gen_vulkan: skipped, no {REGISTRY} (vendor/setup_vulkan_headers.sh)");
        return ExitCode::SUCCESS;
    }
    let done = read(DEF).and_then(|def| generate(&def, &read(REGISTRY)?)).and_then(|(tables, dispatch)| {
        for (path, text) in [(TABLES, tables), (DISPATCH, dispatch)] {
            if mode == "write" { std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))?; }
            else if read(path)? != text { return Err(format!("{path} is not what the def and the registry give: gen_vulkan write")); }
        }
        Ok(())
    });
    match done {
        Ok(()) => { println!("✓  {TABLES} and {DISPATCH} follow {DEF} and {REGISTRY}"); ExitCode::SUCCESS }
        Err(e) => { eprintln!("gen_vulkan: {e}"); ExitCode::FAILURE }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_ashs() {
        for (c, r) in [("pWaitDstStageMask", "p_wait_dst_stage_mask"), ("sType", "s_type"), ("ppEnabledLayerNames", "pp_enabled_layer_names"),
                       ("CmdClearColorImage", "cmd_clear_color_image"), ("pSetLayouts", "p_set_layouts")] {
            assert_eq!(snake(c), r);
        }
        assert_eq!(table("VkSubmitInfo"), "SUBMIT_INFO");
    }

    /// The committed tables are what the sources give; where the registry
    /// was not fetched there is nothing to compare.
    #[test]
    fn the_tables_are_current() {
        let Ok(xml) = std::fs::read_to_string(REGISTRY) else { return };
        let (tables, dispatch) = generate(&read(DEF).unwrap(), &xml).unwrap();
        assert!(tables == read(TABLES).unwrap() && dispatch == read(DISPATCH).unwrap(), "cargo run --bin gen_vulkan -- write");
    }

    /// What the tables cannot say stops the generator.
    #[test]
    fn what_cannot_be_told_is_refused() {
        let xml = |param: &str| format!("<registry><types><type category=\"handle\" objtypeenum=\"VK_OBJECT_TYPE_DEVICE\"><type>VK_DEFINE_HANDLE</type>(<name>VkDevice</name>)</type>
            <type category=\"struct\" name=\"VkS\"><member><type>uint32_t</type> <name>n</name></member><member len=\"n * 2\">const <type>uint32_t</type>* <name>pN</name></member></type></types>
            <commands><command><proto><type>void</type> <name>vkF</name></proto><param><type>VkDevice</type> <name>device</name></param>{param}</command></commands>
            <feature api=\"vulkan\" name=\"VK_VERSION_1_0\"><require><command name=\"vkF\"/></require></feature></registry>");
        let why = |param: &str| generate("VULKAN.1 vkF\n", &xml(param)).err();
        assert_eq!(why("<param><type>uint32_t</type> <name>n</name></param>"), None);
        assert!(why("<param>const <type>float</type> <name>w</name>[2]</param>").unwrap().contains("a fixed length"));
        assert!(why("<param><type>VkS</type>* <name>pS</name></param>").unwrap().contains("an output with pointers"));
        assert!(why("<param>const <type>VkS</type>* <name>pS</name></param>").unwrap().contains("a length that is no plain member"));
        assert!(generate("VULKAN.1 vkNone\n", &xml("")).err().unwrap().contains("not in the registry"));
    }
}
