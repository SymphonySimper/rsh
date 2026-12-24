//! Types and functions of a script, before what is in them is checked.

use crate::ast::{Enum, Function, Name, Script, Struct};
use crate::bytecode::Shape;
use crate::diag::Diag;
use crate::signatures;
use crate::systems::Systems;
use crate::types::Type;

use super::names::list;
use super::{Compiler, EnumInfo, Frame, Signature, StructInfo, VariantInfo};

impl<'s> Compiler<'s> {
    /// Names first, so that types can refer to each other in any order.
    /// Shapes are numbered by position, so that adding a type at the prompt
    /// does not renumber the shapes that values already use.
    pub(super) fn types(&mut self, modules: &[(u16, &Script<'s>)]) {
        let mut defs = Vec::new();
        for (module, script) in modules {
            let structs = script.structs.iter();
            defs.extend(structs.map(|def| (def.span.start, *module, Ok(def))));
            let enums = script.enums.iter();
            defs.extend(enums.map(|def| (def.span.start, *module, Err(def))));
        }
        defs.sort_by_key(|(start, ..)| *start);
        for (_, module, def) in &defs {
            self.module = *module;
            match def {
                Ok(def) => {
                    let index = self.structs.len() as u16;
                    self.name_type(def.name, Type::Struct(index), def.public);
                    self.add_struct(def.name.text, Vec::new());
                }
                Err(def) => {
                    let index = self.enums.len() as u16;
                    self.name_type(def.name, Type::Enum(index), def.public);
                    self.add_enum(def);
                }
            }
        }
        let (mut structs, mut enums) = (signatures::STRUCTS.len(), 0);
        for (_, module, def) in &defs {
            self.module = *module;
            match def {
                Ok(def) => {
                    self.struct_fields(structs, def);
                    structs += 1;
                }
                Err(def) => {
                    for (at, (_, payload)) in def.variants.iter().enumerate() {
                        let payload = payload.iter().map(|ty| self.type_expr(ty)).collect();
                        self.enums[enums].variants[at].payload = payload;
                    }
                    enums += 1;
                }
            }
        }
    }

    pub(super) fn add_enum(&mut self, def: &Enum<'s>) {
        let mut variants: Vec<VariantInfo> = Vec::new();
        for (name, payload) in &def.variants {
            if variants.iter().any(|v| v.name == name.text) {
                let message = format!("variant `{}` is already defined", name.text);
                self.error(name.span, message);
            }
            let shape = self.shapes.len() as u16;
            self.shapes.push(Shape {
                name: name.text.to_owned(),
                fields: Vec::new(),
                len: payload.len() as u16,
            });
            variants.push(VariantInfo {
                name: name.text,
                payload: Vec::new(),
                shape,
            });
        }
        self.enums.push(EnumInfo {
            name: def.name.text,
            variants,
        });
    }

    pub(super) fn struct_fields(&mut self, index: usize, def: &Struct<'s>) {
        let mut fields: Vec<(&str, Type)> = Vec::new();
        for (name, ty) in &def.fields {
            if fields.iter().any(|(other, _)| *other == name.text) {
                let message = format!("field `{}` is already defined", name.text);
                self.error(name.span, message);
            }
            fields.push((name.text, self.type_expr(ty)));
        }
        let info = &mut self.structs[index];
        let shape = &mut self.shapes[info.shape as usize];
        shape.fields = fields.iter().map(|(name, _)| (*name).to_owned()).collect();
        shape.len = fields.len() as u16;
        info.fields = fields;
    }

    pub(super) fn signature(&mut self, def: &Function<'s>) {
        let index = self.funcs.len() as u16;
        self.funcs.push(None);
        let params = def.params.iter();
        let params = params
            .map(|p| p.ty.as_ref().map_or(Type::Unknown, |ty| self.type_expr(ty)))
            .collect();
        let ret = def.ret.as_ref().map_or(Type::Unit, |ty| self.type_expr(ty));
        let signature = Signature {
            index,
            params,
            ret,
            public: def.public,
            systems: def.systems,
        };
        self.add_function(def.name, signature);
    }

    pub(super) fn function_body(&mut self, def: &Function<'s>, index: usize) {
        let key = (self.module, def.name.text);
        let Signature { params, ret, .. } = self.functions[&key].clone();
        self.systems = def.systems;
        self.frames.push(Frame::new(ret.clone()));
        for (param, ty) in def.params.iter().zip(params) {
            self.param(param, ty);
        }
        let end = def.body.tail.as_ref().map_or(def.body.span, |e| e.span);
        self.body(&ret, end, |c, dst| c.block(&def.body, Some(&ret), dst));
        self.funcs[index] = self.end_function();
    }

    /// One name can stand for a function on each system.
    pub(super) fn add_function(&mut self, name: Name<'s>, new: Signature) {
        let key = (self.module, name.text);
        let Some(old) = self.functions.get_mut(&key) else {
            self.functions.insert(key, new);
            return;
        };
        let both = old.systems.and(new.systems);
        let same = old.params == new.params && old.ret == new.ret && old.public == new.public;
        old.systems = old.systems.or(new.systems);
        if new.systems.is_here() {
            old.index = new.index;
        }
        let text = name.text;
        if !both.is_empty() {
            let mut message = format!("function `{text}` is already defined");
            if both != Systems::ALL {
                message += &format!(" for {}", list(&both.names()));
            }
            self.error(name.span, message);
        } else if !same {
            let message = format!("`{text}` differs between systems");
            let help =
                "it needs the same parameters, the same result and the same `pub` everywhere";
            self.diags.push(Diag::new(name.span, message).help(help));
        }
    }

    pub(super) fn add_struct(&mut self, name: &'s str, fields: Vec<(&'s str, Type)>) {
        let shape = self.shapes.len() as u16;
        self.shapes.push(Shape {
            name: name.to_owned(),
            fields: fields.iter().map(|(name, _)| (*name).to_owned()).collect(),
            len: fields.len() as u16,
        });
        self.structs.push(StructInfo {
            name,
            fields,
            shape,
        });
    }
}
