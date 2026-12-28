//! What Web IDL says, once read.

/// A whole set of IDL files, as one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Idl {
    pub interfaces: Vec<Interface>,
    pub enums: Vec<Enum>,
    pub dictionaries: Vec<Dictionary>,
    pub typedefs: Vec<Typedef>,
    pub callbacks: Vec<Callback>,
    pub includes: Vec<Includes>,
}

impl Idl {
    /// Add what another set of files says. Partials and mixins are put
    /// together by `check`, once everything is read.
    pub fn merge(&mut self, other: Idl) {
        self.interfaces.extend(other.interfaces);
        self.enums.extend(other.enums);
        self.dictionaries.extend(other.dictionaries);
        self.typedefs.extend(other.typedefs);
        self.callbacks.extend(other.callbacks);
        self.includes.extend(other.includes);
    }

    /// The interface with this name.
    pub fn interface(&self, name: &str) -> Option<&Interface> {
        self.interfaces
            .iter()
            .find(|interface| interface.name == name)
    }

    /// The interface with this name, to change.
    pub fn interface_mut(&mut self, name: &str) -> Option<&mut Interface> {
        self.interfaces
            .iter_mut()
            .find(|interface| interface.name == name)
    }
}

/// An interface, with every member of its partials.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Interface {
    pub name: String,
    pub parent: Option<String>,
    /// `[Exposed=Window]` and the like, on the interface.
    pub ext: Vec<Ext>,
    pub members: Vec<Member>,
    /// Read from a `partial interface`, to be completed by a full one.
    pub partial: bool,
    /// An `interface mixin`, whose members go to the interfaces that
    /// include it.
    pub mixin: bool,
    /// A `callback interface`: a type a script passes a function, or an
    /// object with the operation on it, for. It has nothing to bind.
    pub callback: bool,
}

/// An extended attribute: `[PutForwards=href]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ext {
    pub name: String,
    /// What follows `=`, as written.
    pub value: Option<String>,
}

impl Interface {
    pub fn has(&self, name: &str) -> bool {
        self.ext.iter().any(|ext| ext.name == name)
    }

    /// The value of the extended attribute `name`, if it has one.
    pub fn value_of(&self, name: &str) -> Option<&str> {
        self.ext
            .iter()
            .find(|ext| ext.name == name)?
            .value
            .as_deref()
    }

    /// The interface's operations, attributes and constants by name.
    pub fn member(&self, name: &str) -> Option<&Member> {
        self.members
            .iter()
            .find(|member| member.name() == Some(name))
    }
}

/// One member of an interface.
#[derive(Clone, Debug, PartialEq)]
pub enum Member {
    Attribute(Attribute),
    Operation(Operation),
    Constant(Constant),
    /// `iterable<X>`, `setlike<X>`, `maplike<K, V>` and the rest.
    Iterable(Iterable),
}

impl Member {
    /// What scripts call it, when scripts call it.
    pub fn name(&self) -> Option<&str> {
        match self {
            Member::Attribute(attribute) => Some(&attribute.name),
            Member::Operation(operation) => operation.name.as_deref(),
            Member::Constant(constant) => Some(&constant.name),
            Member::Iterable(_) => None,
        }
    }

    /// The extended attributes written before it.
    pub fn ext(&self) -> &[Ext] {
        match self {
            Member::Attribute(attribute) => &attribute.ext,
            Member::Operation(operation) => &operation.ext,
            Member::Constant(constant) => &constant.ext,
            Member::Iterable(iterable) => &iterable.ext,
        }
    }
}

/// An attribute: `readonly attribute DOMString name`.
#[derive(Clone, Debug, PartialEq)]
pub struct Attribute {
    pub name: String,
    pub type_: IdlType,
    pub readonly: bool,
    pub ext: Vec<Ext>,
    /// `inherit attribute`.
    pub inherit: bool,
    /// `stringifier attribute`: the interface turns into this as a string.
    pub stringifier: bool,
}

/// An operation: `undefined appendData(DOMString data)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Operation {
    /// `None` for a special operation: a `getter` or a `setter`.
    pub name: Option<String>,
    pub return_type: IdlType,
    pub args: Vec<Argument>,
    pub ext: Vec<Ext>,
    /// How many came before it with the same name, for overload.
    pub overload: usize,
    pub is_static: bool,
    pub special: Option<Special>,
}

/// An operation named by a keyword.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Special {
    Getter,
    Setter,
    Deleter,
    Stringifier,
}

impl Operation {
    /// The arguments a call cannot do without. A variadic one is never
    /// needed.
    pub fn required(&self) -> usize {
        self.args
            .iter()
            .filter(|arg| !arg.optional && !arg.variadic)
            .count()
    }

    pub fn has(&self, name: &str) -> bool {
        self.ext.iter().any(|ext| ext.name == name)
    }
}

impl Attribute {
    pub fn has(&self, name: &str) -> bool {
        self.ext.iter().any(|ext| ext.name == name)
    }
}

/// An argument of an operation or callback.
#[derive(Clone, Debug, PartialEq)]
pub struct Argument {
    pub name: String,
    pub type_: IdlType,
    pub optional: bool,
    pub default: Option<DefaultValue>,
    /// `...nodes`: as many as come.
    pub variadic: bool,
    pub ext: Vec<Ext>,
}

impl Argument {
    pub fn has(&self, name: &str) -> bool {
        self.ext.iter().any(|ext| ext.name == name)
    }
}

/// An argument's default value, as written.
#[derive(Clone, Debug, PartialEq)]
pub enum DefaultValue {
    Integer(i64),
    Float(f64),
    Str(String),
    Bool(bool),
    Null,
    /// `[]`.
    EmptySequence,
    /// `{}`.
    EmptyDictionary,
    /// An identifier: an enum value or `Infinity`.
    Ident(String),
}

/// A constant: `const unsigned short ELEMENT_NODE = 1`.
#[derive(Clone, Debug, PartialEq)]
pub struct Constant {
    pub name: String,
    pub type_: IdlType,
    pub value: DefaultValue,
    pub ext: Vec<Ext>,
}

/// An iterable declaration.
#[derive(Clone, Debug, PartialEq)]
pub struct Iterable {
    pub kind: String,
    pub args: Vec<IdlType>,
    pub ext: Vec<Ext>,
}

/// An enumeration: `enum Finish { "keep", "poweroff" }`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Enum {
    pub name: String,
    pub values: Vec<String>,
}

/// A dictionary's member.
#[derive(Clone, Debug, PartialEq)]
pub struct DictMember {
    pub name: String,
    pub type_: IdlType,
    pub required: bool,
    pub default: Option<DefaultValue>,
    pub ext: Vec<Ext>,
}

/// A dictionary: `interface Init { DOMString name = ""; }`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dictionary {
    pub name: String,
    pub parent: Option<String>,
    pub members: Vec<DictMember>,
    pub partial: bool,
}

/// `type Foo = sequence<long>`.
#[derive(Clone, Debug, PartialEq)]
pub struct Typedef {
    pub name: String,
    pub type_: IdlType,
}

/// `callback Callback = undefined (long code)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Callback {
    pub name: String,
    pub return_type: IdlType,
    pub args: Vec<Argument>,
}

/// `interface A includes B`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Includes {
    pub interface: String,
    pub mixin: String,
}

/// A type, as IDL writes it.
#[derive(Clone, Debug, PartialEq)]
pub enum IdlType {
    Boolean,
    Byte,
    Octet,
    Short,
    UnsignedShort,
    Long,
    UnsignedLong,
    LongLong,
    UnsignedLongLong,
    Float,
    UnrestrictedFloat,
    Double,
    UnrestrictedDouble,
    DomString,
    UsvString,
    ByteString,
    Object,
    Any,
    Undefined,
    /// A name to resolve: an interface, an enum, a dictionary, a callback
    /// or a typedef.
    Named(String),
    Sequence(Box<IdlType>),
    FrozenArray(Box<IdlType>),
    Record(Box<IdlType>, Box<IdlType>),
    Promise(Box<IdlType>),
    Union(Vec<IdlType>),
    Nullable(Box<IdlType>),
}

impl IdlType {
    /// The type without its `?`.
    pub fn inner(&self) -> &IdlType {
        match self {
            IdlType::Nullable(inner) => inner.inner(),
            other => other,
        }
    }

    pub fn is_nullable(&self) -> bool {
        matches!(self, IdlType::Nullable(_))
    }

    /// The name it is, if it is one.
    pub fn named(&self) -> Option<&str> {
        match self.inner() {
            IdlType::Named(name) => Some(name),
            _ => None,
        }
    }
}
