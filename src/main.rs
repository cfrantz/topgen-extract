use anyhow::{anyhow, Context};
use ip::SwAccess;
use quote::quote;
use serde::{Deserialize, Deserializer};
use serde_derive::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    str::FromStr,
};
use ureg_schema::{FieldType, RegisterBlock, RegisterType};

mod ip;

#[derive(Deserialize, Debug)]
struct Top {
    name: String,
    xbar: Vec<XBar>,
    #[serde(rename = "interrupt")]
    interrupts: Vec<Interrupt>,
    #[serde(rename = "module")]
    modules: Vec<Module>,
}

fn deserialize_base_addr<'de, D: Deserializer<'de>>(
    data: D,
) -> Result<BTreeMap<String, u32>, D::Error> {
    use serde::de::{Error, Unexpected};
    let map = BTreeMap::<String, String>::deserialize(data)?;
    let mut result = BTreeMap::new();
    for (key, str_value) in map {
        if !str_value.starts_with("0x") {
            return Err(D::Error::invalid_value(
                Unexpected::Str(&str_value),
                &"A string starting with 0x",
            ));
        }
        result.insert(
            key,
            u32::from_str_radix(&str_value[2..], 16).map_err(D::Error::custom)?,
        );
    }
    Ok(result)
}

#[derive(Clone, Deserialize, Debug)]
struct Module {
    name: String,

    #[serde(rename = "type")]
    ty: String,

    #[serde(deserialize_with = "deserialize_base_addr")]
    base_addrs: BTreeMap<String, u32>,
}
impl Module {
    fn reg_addr(&self, bank_name: &str) -> Option<u32> {
        self.base_addrs.get(bank_name).copied()
    }
}

#[derive(Clone, Deserialize, Debug)]
struct Interrupt {
    name: String,
    module_name: String,
    width: u32,
}

#[derive(Deserialize, Debug)]
struct XBar {
    name: String,
    nodes: Vec<Node>,
}

#[derive(Deserialize, Debug)]
struct Node {
    name: String,
    inst_type: Option<String>,

    #[serde(rename = "type")]
    ty: String,

    #[serde(default)]
    #[serde(rename = "addr_range")]
    addr_ranges: Vec<AddrRange>,
}

fn deserialize_hex_u32<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    use serde::de::{Error, Unexpected};
    let s = String::deserialize(d)?;
    if !s.starts_with("0x") {
        return Err(D::Error::invalid_value(
            Unexpected::Str(&s),
            &"A string starting with 0x",
        ));
    }
    u32::from_str_radix(&s[2..], 16).map_err(D::Error::custom)
}

#[derive(Deserialize, Debug)]
struct AddrRange {
    #[serde(deserialize_with = "deserialize_hex_u32")]
    base_addr: u32,

    #[serde(deserialize_with = "deserialize_hex_u32")]
    size_byte: u32,
}

#[derive(Deserialize, Debug)]
struct BaseAddr {
    #[serde(deserialize_with = "deserialize_hex_u32")]
    hart: u32,
}

struct Peripheral {
    mmio_range: std::ops::Range<u64>,
}

fn camel_case(name: &str) -> String {
    let mut result = String::new();
    let mut capitalize = false;
    for ch in name.chars() {
        if ch == '_' {
            capitalize = true;
            continue;
        }
        if capitalize {
            capitalize = false;
            result.push(ch.to_ascii_uppercase());
        } else {
            result.push(ch);
        }
    }
    result
}

fn name_to_8cc(name: &str) -> String {
    let name = match name {
        "rv_dm.regs" => "debugReg",
        "rv_dm.mem" => "debugMem",
        "flash_ctrl.core" => "flashCtl",
        "flash_ctrl.prim" => "flashPrm",
        "flash_ctrl.mem" => "flashMem",
        "otp_ctrl.core" => "otpCtrl",
        "optp_ctrl.prim" => "otpCtrlP",
        "entropy_src" => "entropy",
        "rv_core_ibex.cfg" => "ibexCfg",
        "sram_ctrl_main.ram" => "sram",
        "sram_ctrl_main.regs" => "sramRegs",
        "sram_ctrl_ret_aon.regs" => "sramAonR",
        "sram_ctrl_ret_aon.ram" => "sramAon",
        "alert_handler" => "alertHan",
        "rom_ctrl.rom" => "rom",
        "rom_ctrl.regs" => "romCtrl",
        s => s,
    };
    let name = name.trim_end_matches("_aon");
    let name = name.replace(".", "_");
    let name = name.replace("device", "dev");
    let mut name = name.replace("_aon_", "_");
    if name.ends_with("_prim") {
        name = format!("{}_p", &name[..name.len() - 5]);
    }
    if name.ends_with("_regs") {
        name = format!("{}_r", &name[..name.len() - 5]);
    }

    if name.len() > 8 {
        name = name.trim_end_matches("_ctrl").into();
    }
    name = camel_case(&name);
    if name.len() <= 8 {
        return format!("{name:<8}");
    }
    format!("???{name}")
}

fn chip_to_bazel(hjson_path: &Path) -> anyhow::Result<()> {
    let hjson = std::fs::read_to_string(&hjson_path)?;
    let top: Top = serde_hjson::from_str(&hjson)?;

    let mut nodes = vec![];
    let mut node_interrupts = HashMap::<String, Vec<Interrupt>>::new();

    for xbar in &top.xbar {
        for node in &xbar.nodes {
            if node.ty != "device" || node.name == "peri" {
                continue;
            }
            nodes.push(node);
        }
    }
    let mut interrupts: Vec<Interrupt> = top
        .interrupts
        .iter()
        .map(|irq| {
            (0..irq.width).map(|i| {
                let irq_name = if irq.name == "gpio_gpio" {
                    "gpio"
                } else {
                    &irq.name
                };
                Interrupt {
                    name: format!(
                        "{}{}",
                        irq_name,
                        if irq.width == 1 {
                            "".to_string()
                        } else {
                            i.to_string()
                        }
                    ),
                    width: 1,
                    ..irq.clone()
                }
            })
        })
        .flatten()
        .collect();
    for interrupt in interrupts.iter_mut() {
        if interrupt.name == "gpio_gpio" {
            interrupt.name = "gpio".to_string();
        }
    }

    for (index, interrupt) in interrupts.iter().enumerate() {
        node_interrupts
            .entry(interrupt.module_name.clone())
            .or_default()
            .push(interrupt.clone());
        println!("mutask_irq(");
        println!("    name = {:?},", format!("irq_{}", interrupt.name));
        println!("    index = {:?},", index + 1);
        println!(")");
    }

    for node in &nodes {
        for arange in &node.addr_ranges {
            let start = arange.base_addr;
            println!("mutask_peripheral(");
            println!("    name = {:?},", node.name.replace(".", "_"));
            println!("    id = {:?},", name_to_8cc(&node.name));
            println!("    mmio_start_addr = {:#x},", start);
            println!(
                "    mmio_end_addr = {:#x},  # {} bytes",
                start + arange.size_byte,
                arange.size_byte
            );
            if let Some(interrupts) = node_interrupts.get(&node.name) {
                println!("    irqs = [");
                for interrupt in interrupts {
                    println!("        {:?},", format!(":irq_{}", interrupt.name));
                }
                println!("    ],");
            }
            println!(")");
        }
    }
    println!("mutask_chip(");
    println!("    peripherals = [");
    for node in nodes {
        println!("        {:?},", format!(":{}", node.name.replace(".", "_")));
    }
    println!("    ],");
    println!("    irqs = [");
    for interrupt in &interrupts {
        println!(
            "        {:?},",
            format!(":irq_{}", interrupt.name.replace(".", "_"))
        );
    }
    println!("    ],");
    println!(")");
    Ok(())
}

fn field_ty(access: SwAccess) -> ureg_schema::FieldType {
    use ureg_schema::FieldType;

    match access {
        SwAccess::Ro => FieldType::RO,
        SwAccess::Rw => FieldType::RW,
        SwAccess::Wo => FieldType::WO,
        SwAccess::Rw0c => FieldType::W0C,
        SwAccess::Rw0s => FieldType::W0S,
        SwAccess::Rw1c => FieldType::W1C,
        SwAccess::Rw1s => FieldType::W1S,
        SwAccess::R0w1c => FieldType::W1C,
        SwAccess::Rc => FieldType::RO,
    }
}

fn enum_ty(bitrange: (u8, u8), e: &[ip::EnumValue]) -> Option<Rc<ureg_schema::Enum>> {
    if e.len() == 0 {
        return None;
    }

    Some(Rc::new(ureg_schema::Enum {
        name: None,
        variants: e
            .iter()
            .map(|val| {
                ureg_schema::EnumVariant {
                    name: val.name.clone(),
                    value: val.value,
                    // TODO: Add desc
                }
            })
            .collect(),
        bit_width: bitrange.0 - bitrange.1 + 1,
    }))
}

fn parse_bitrange(s: &str) -> anyhow::Result<(u8, u8)> {
    if let Some((start, end)) = s.split_once(':') {
        return Ok((u8::from_str(start)?, u8::from_str(end)?));
    };
    let val = u8::from_str(s)?;
    return Ok((val, val));
}

fn convert_reg_ty(reg: &ip::Register, offset: u64) -> anyhow::Result<ureg_schema::RegisterType> {
    let mut fields = vec![];
    for field in &reg.fields {
        let range = parse_bitrange(&field.bits)?;
        fields.push(ureg_schema::RegisterField {
            name: field.name.clone(),
            ty: field_ty(field.swaccess),
            default_val: field.resval.as_num(),
            comment: field.desc.clone(),
            enum_type: enum_ty(range, &field.enums),
            position: range.1,
            width: range.0 - range.1 + 1,
        })
    }

    Ok(ureg_schema::RegisterType {
        name: None,
        width: ureg_schema::RegisterWidth::_32,
        fields: fields,
    })
}

fn ip_json_to_ureg_block(
    block_name: &str,
    cmds: &[ip::RegisterCmd],
) -> anyhow::Result<RegisterBlock> {
    let mut offset = 0;
    let mut registers = vec![];
    for cmd in cmds {
        match cmd {
            ip::RegisterCmd::MultiReg { multireg } => {
                let mut ty = convert_reg_ty(&multireg.register, offset)?;
                let mut reg_count = multireg.count;
                let item_width = u64::from(
                    ty.fields
                        .iter()
                        .map(|f| f.position.checked_add(f.width).unwrap())
                        .max()
                        .ok_or_else(|| {
                            anyhow!(
                                "No fields in multireg {}.{}",
                                block_name,
                                multireg.register.name
                            )
                        })?,
                );
                let reg_width_bits = ty.width.in_bytes() * 8;
                let repeats_per_reg = reg_width_bits / item_width;
                if multireg.compact && repeats_per_reg > 1 {
                    let fields = std::mem::take(&mut ty.fields);
                    reg_count =
                        (multireg.count + (reg_width_bits - 1) / item_width) / repeats_per_reg;
                    for i in 0..reg_count {
                        let mut ty = ty.clone();
                        for j in
                            0..repeats_per_reg.min(multireg.count - i * reg_width_bits / item_width)
                        {
                            for f in &fields {
                                ty.fields.push(ureg_schema::RegisterField {
                                    name: format!("{}{}", f.name, i * reg_width_bits + j),
                                    position: u8::try_from(j * item_width + u64::from(f.position))
                                        .unwrap(),
                                    ..f.clone()
                                })
                            }
                        }
                        registers.push(Rc::new(ureg_schema::Register {
                            name: format!("{}{}", multireg.register.name.trim_end_matches('0'), i),
                            default_val: default_val_from_fields(&ty.fields),
                            comment: multireg.register.desc.clone(),
                            offset,
                            array_dimensions: vec![],
                            ty: Rc::new(ty),
                        }));
                        offset += 4;
                    }
                    continue;
                } else {
                    registers.push(Rc::new(ureg_schema::Register {
                        name: multireg.register.name.clone(),
                        default_val: default_val_from_fields(&ty.fields),
                        comment: multireg.register.desc.clone(),
                        offset,
                        array_dimensions: vec![reg_count],
                        ty: Rc::new(ty),
                    }));
                    offset += 4 * reg_count;
                }
            }
            ip::RegisterCmd::Reserved { reserved } => offset += reserved * 4,
            ip::RegisterCmd::Window { window } => {
                registers.push(Rc::new(ureg_schema::Register {
                    name: window.name.clone(),
                    default_val: 0,
                    comment: window.desc.clone(),
                    offset,
                    array_dimensions: vec![window.items],
                    ty: Rc::new(RegisterType {
                        name: None,
                        width: ureg_schema::RegisterWidth::_32,
                        fields: vec![ureg_schema::RegisterField {
                            name: "value".into(),
                            ty: field_ty(window.swaccess),
                            default_val: 0,
                            comment: "".into(),
                            enum_type: None,
                            position: 0,
                            width: window.validbits,
                        }],
                    }),
                }));
                offset += 4 * window.items;
            }
            ip::RegisterCmd::Single(register) => {
                let ty = convert_reg_ty(register, offset)?;
                registers.push(Rc::new(ureg_schema::Register {
                    name: register.name.clone(),
                    default_val: default_val_from_fields(&ty.fields),
                    comment: register.desc.clone(),
                    offset,
                    array_dimensions: vec![],
                    ty: Rc::new(ty),
                }));
                offset += 4;
            }
            ip::RegisterCmd::Other(j) => {
                panic!("PANIC {j:#?}");
            }
        }
    }
    let block = RegisterBlock {
        name: block_name.to_string(),
        registers,
        ..Default::default()
    };
    return Ok(block);
}

fn find_ip_json(
    opentitan_repo_path: &Path,
    top_name: &str,
    ip_name: &str,
) -> anyhow::Result<PathBuf> {
    let mut result = Err(anyhow!(
        "Unable to find IP json for {ip_name} in repo {}",
        opentitan_repo_path.display()
    ));
    for path in [
        opentitan_repo_path.join(format!("hw/ip/{ip_name}/data/{ip_name}.hjson")),
        opentitan_repo_path.join(format!(
            "hw/{top_name}/ip_autogen/{ip_name}/data/{ip_name}.hjson"
        )),
        opentitan_repo_path.join(format!("hw/{top_name}/ip/{ip_name}/data/{ip_name}.hjson")),
    ] {
        if path.exists() {
            if let Ok(previously_found_path) = &result {
                return Err(anyhow!("IP with name {ip_name:?} found in conflicting locations {path:?} and {previously_found_path:?}"));
            };
            result = Ok(path)
        }
    }
    result
}

fn fs_write(path: &Path, out: &[u8]) -> anyhow::Result<()> {
    fs::write(path, out).with_context(|| format!("while writing {path:?}"))
}

fn run_cmd(cmd: &mut Command, input: Option<&[u8]>) -> anyhow::Result<String> {
    cmd.stdin(Stdio::piped());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    let program = cmd.get_program().to_os_string();
    let args: Vec<_> = cmd.get_args().map(|a| a.to_os_string()).collect();
    let ctx = || format!("While running command {:?} with args {:?}", program, args);

    let mut subprocess = cmd.spawn().with_context(ctx)?;
    if let (Some(mut stdin), Some(input)) = (subprocess.stdin.take(), input) {
        std::io::Write::write_all(&mut stdin, input)?;
    }
    let output = subprocess.wait_with_output().with_context(ctx)?;
    if output.status.success() {
        Ok(String::from_utf8(output.stdout).with_context(ctx)?)
    } else {
        return Err(anyhow!(format!(
            "subprocess exited with error\nstdout: {} stderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        )))
        .with_context(ctx);
    }
}

fn rustfmt(s: &str) -> anyhow::Result<String> {
    run_cmd(&mut Command::new("rustfmt"), Some(s.as_bytes()))
}

fn default_val_from_fields<'a>(
    fields: impl IntoIterator<Item = &'a ureg_schema::RegisterField>,
) -> u64 {
    // TODO: Upstream this helper into ureg_schema
    fields.into_iter().fold(0, |reset, field| {
        let width_mask = (1 << field.width) - 1;
        reset | ((field.default_val & width_mask) << field.position)
    })
}

fn set_enum_name(
    block: &mut RegisterBlock,
    reg_name: &str,
    field_name: &str,
    new_enum_name: String,
) -> anyhow::Result<()> {
    // TODO Upstream this helper into ureg_schema.
    let Some(reg) = block.registers.iter_mut().find(|reg| reg.name == reg_name) else {
        return Err(anyhow!("Unknown register {reg_name:?}"));
    };
    let reg = Rc::make_mut(reg);
    let reg_ty = Rc::make_mut(&mut reg.ty);
    let Some(field) = reg_ty
        .fields
        .iter_mut()
        .find(|field| field.name == field_name)
    else {
        return Err(anyhow!(
            "Unknown field {field_name:?} in register {reg_name:?}"
        ));
    };
    let Some(enum_type) = field.enum_type.as_mut() else {
        return Err(anyhow!(
            "Not enum found for field {field_name:?} in register {reg_name:?}"
        ));
    };
    let enum_type = Rc::make_mut(enum_type);
    enum_type.name = Some(new_enum_name);
    Ok(())
}
fn tweak_field(
    block: &mut RegisterBlock,
    reg_name: &str,
    field_name: &str,
    tweak: impl FnOnce(&mut ureg_schema::RegisterField),
) -> anyhow::Result<()> {
    // TODO Upstream this helper into ureg_schema.
    let Some(reg) = block.registers.iter_mut().find(|reg| reg.name == reg_name) else {
        return Err(anyhow!("Unknown register {reg_name:?}"));
    };
    let reg = Rc::make_mut(reg);
    let reg_ty = Rc::make_mut(&mut reg.ty);
    let Some(field) = reg_ty
        .fields
        .iter_mut()
        .find(|field| field.name == field_name)
    else {
        return Err(anyhow!(
            "Unknown field {field_name:?} in register {reg_name:?}"
        ));
    };
    tweak(field);
    Ok(())
}

fn should_skip_block(block: &mut RegisterBlock) -> bool {
    match block.name.as_str() {
        // The duplicate field names in these redacted registers wreak havok with
        // ureg type-naming heuristics. Skip, since we should never need these.
        "flash_ctrl_prim" => true,
        _ => false,
    }
}

fn tweak(block: &mut RegisterBlock) -> anyhow::Result<()> {
    match block.name.as_str() {
        "flash_ctrl_core" => {
            // These enums have conflicting names.
            set_enum_name(block, "REGION_CFG_REGWEN", "REGION", "CfgRegionWen".into())?;
            set_enum_name(
                block,
                "BANK0_INFO0_REGWEN",
                "REGION",
                "InfoRegionWen".into(),
            )?;
            set_enum_name(
                block,
                "BANK0_INFO1_REGWEN",
                "REGION",
                "InfoRegionWen".into(),
            )?;
            set_enum_name(
                block,
                "BANK0_INFO2_REGWEN",
                "REGION",
                "InfoRegionWen".into(),
            )?;
            set_enum_name(
                block,
                "BANK1_INFO0_REGWEN",
                "REGION",
                "InfoRegionWen".into(),
            )?;
            set_enum_name(
                block,
                "BANK1_INFO1_REGWEN",
                "REGION",
                "InfoRegionWen".into(),
            )?;
            set_enum_name(
                block,
                "BANK1_INFO2_REGWEN",
                "REGION",
                "InfoRegionWen".into(),
            )?;

            // multi-bit w1c
            tweak_field(block, "DIS", "VAL", |field| field.ty = FieldType::RW)?;
        }
        "hmac" => {
            tweak_field(block, "CMD", "hash_continue", |field| field.ty = FieldType::WO)?;
            tweak_field(block, "CMD", "hash_stop", |field| field.ty = FieldType::WO)?;
            tweak_field(block, "CMD", "hash_process", |field| field.ty = FieldType::WO)?;
            tweak_field(block, "CMD", "hash_continue", |field| field.ty = FieldType::WO)?;
        }
        "lc_ctrl" => {
            // These enums have 4 billion possibilities, which ureg doesn't support
            block.remove_enums(&[
                ("LC_STATE", "STATE"),
                ("LC_ID_STATE", "STATE"),
                ("TRANSITION_TARGET", "STATE"),
            ]);
        }
        "csrng" => {
            // multi-bit w1c
            tweak_field(block, "HW_EXC_STS", "HW_EXC_STS", |field| {
                field.ty = FieldType::RW
            })?;
        }
        "keymgr" => {
            // ureg doesn't support w1c for fields larger than a single bit.
            // Users should follow the instructions manually.
            tweak_field(block, "OP_STATUS", "STATUS", |field| {
                field.ty = FieldType::RW
            })?;
        }
        "rv_core_ibex" => {
            // multi-bit w1c
            tweak_field(block, "SW_FATAL_ERR", "VAL", |field| {
                field.ty = FieldType::RW
            })?;
        }
        "sram_ctrl_regs" => {
            // multi-bit w1c
            tweak_field(block, "SCR_KEY_ROTATED", "SUCCESS", |field| {
                field.ty = FieldType::RW
            })?;
        }
        _ => {}
    }
    Ok(())
}

fn chip_to_ureg(opentitan_repo_path: &Path, top_name: &str, out_dir: &Path) -> anyhow::Result<()> {
    let top_hjson_path =
        opentitan_repo_path.join(format!("hw/{top_name}/data/autogen/{top_name}.gen.hjson"));
    let hjson = std::fs::read_to_string(&top_hjson_path)?;
    let top: Top = serde_hjson::from_str(&hjson)?;
    let mut modules_by_type: BTreeMap<&str, Vec<&Module>> = BTreeMap::new();
    for module in &top.modules {
        modules_by_type.entry(&module.ty).or_default().push(module);
    }

    let mut build_contents = Vec::<u8>::new();
    use std::io::Write;
    writeln!(
        &mut build_contents,
        "load(\"@rules_rust//rust:defs.bzl\", \"rust_library\")"
    )
    .unwrap();
    writeln!(&mut build_contents).unwrap();

    for (module_type, modules) in modules_by_type {
        let ip_json_path = find_ip_json(opentitan_repo_path, top_name, module_type)?;
        let ctx = || format!("While collecting registers from {:?}", ip_json_path);
        let bazel_result = Command::new("bazel")
            .current_dir(opentitan_repo_path)
            .arg("run")
            .arg("util:regtool")
            .arg("--")
            .arg("-j")
            .arg(&ip_json_path)
            .output()
            .with_context(ctx)?;
        if !bazel_result.status.success() {
            return Err(anyhow!(
                "Error running regtool: {} {}",
                String::from_utf8_lossy(&bazel_result.stdout),
                String::from_utf8_lossy(&bazel_result.stderr)
            ));
        }
        let hjson = std::str::from_utf8(&bazel_result.stdout).with_context(ctx)?;
        let ip: ip::Ip = serde_json::from_str(&hjson)?;

        for (bank_name, regs) in ip.registers.banks() {
            let block_name = if ip.registers.num_banks() == 1 {
                module_type.to_string()
            } else {
                format!("{module_type}_{bank_name}")
            };
            let mut block = ip_json_to_ureg_block(&block_name, &regs).with_context(ctx)?;
            for module in &modules {
                let Some(address) = module.reg_addr(&bank_name) else {
                    return Err(anyhow!(
                        "Can't find address for bank {bank_name:?} in module {module_type:?}"
                    ));
                };
                block.instances.push(ureg_schema::RegisterBlockInstance {
                    name: module.name.clone(),
                    address,
                });
            }
            if should_skip_block(&mut block) {
                continue;
            }
            tweak(&mut block)?;
            //fs_write(&out_dir.join(format!("{block_name}.debug.txt")), format!("{block:#x?}").as_bytes())?;
            let validated_block = block.validate_and_dedup()?;
            let code = ureg_codegen::generate_code(
                &validated_block,
                ureg_codegen::Options {
                    module: quote! {},
                    extern_types: Default::default(),
                    add_register_into_methods: true,
                },
            );
            let rs_file = &out_dir.join(format!("{block_name}.rs"));
            fs_write(rs_file, rustfmt(&code.to_string())?.as_bytes())?;

            writeln!(&mut build_contents, "rust_library(").unwrap();
            writeln!(&mut build_contents, "    name = {block_name:?},").unwrap();
            writeln!(&mut build_contents, "    srcs = [\"{block_name}.rs\"],").unwrap();
            writeln!(&mut build_contents, "    edition = \"2024\",").unwrap();
            writeln!(
                &mut build_contents,
                "    visibility = [\"//visibility:public\"],"
            )
            .unwrap();
            writeln!(&mut build_contents, "    deps = [\"@ureg\"],").unwrap();
            writeln!(&mut build_contents, ")").unwrap();
            writeln!(&mut build_contents).unwrap();
        }
    }
    fs_write(&out_dir.join("BUILD.bazel"), &build_contents)?;
    Ok(())
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let action = &args[1];
    let result = match action.as_str() {
        "chip_to_bazel" => chip_to_bazel(&Path::new(&args[2])),
        "chip_to_ureg" => chip_to_ureg(&Path::new(&args[2]), &args[3], &Path::new(&args[4])),
        unknown => panic!("Unrecognized action {unknown:?}"),
    };
    match result {
        Ok(()) => {}
        Err(e) => eprintln!("{e:#}"),
    }
}
