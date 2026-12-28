//! The frames of a page as each realm knows them: the frame that shows
//! this one, the frames it shows, and the messages posted from one to
//! another. Which realm is which frame is the loader's to say.

use std::collections::HashMap;

use stint_dom::NodeKey;
use stint_js::Engine;
use v8::{Global, Local, Object, PinScope, Value};

use crate::Realm;
use crate::interop::{self, Thrown};
use crate::structured_clone::Sent;

/// A frame of the page: the realm its window answers in, and the `iframe`
/// that shows it, which is in the document of whoever refers to the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub realm: u32,
    pub element: NodeKey,
}

/// A message posted to a window, waiting to be delivered.
pub struct Post {
    pub data: Sent,
    /// The origin of the frame that posted it.
    pub origin: String,
    /// The realm of the frame that posted it.
    pub from: u32,
    /// The origin the poster asked for: `*`, or `/`, which is its own.
    pub for_origin: String,
}

/// What a realm knows of the other frames of its page.
#[derive(Default)]
pub struct Frames {
    /// The frame whose document holds the `iframe` showing this one.
    pub parent: Option<Frame>,
    /// The top-level frame of the page.
    pub top: Option<u32>,
    /// The frames this one shows, in the order their `iframe`s come.
    pub children: Vec<Frame>,
    /// The `iframe` elements that were refused a frame, as a page shows
    /// so many and no more. Nothing more is done for them.
    pub refused: Vec<NodeKey>,
    /// What was posted to this window and not yet delivered.
    posted: Vec<Post>,
    /// How another origin's window is stood in for, which web.js says
    /// when it is installed.
    stand_in: Option<Global<v8::Function>>,
    /// The window of each frame of another origin, as this realm may have
    /// it.
    foreign: HashMap<u32, Global<Object>>,
}

impl Frames {
    /// Note that web.js stands in for another origin's window with `maker`.
    pub fn set_stand_in(&mut self, maker: Global<v8::Function>) {
        self.stand_in = Some(maker);
    }

    /// The frame the `iframe` `element` of this realm's document shows.
    pub fn child(&self, element: NodeKey) -> Option<Frame> {
        self.children
            .iter()
            .copied()
            .find(|frame| frame.element == element)
    }

    /// Note that the `iframe` `element` was refused a frame.
    pub fn refuse(&mut self, element: NodeKey) {
        if !self.refused.contains(&element) {
            self.refused.push(element);
        }
    }

    /// Whether the `iframe` `element` was refused a frame.
    pub fn was_refused(&self, element: NodeKey) -> bool {
        self.refused.contains(&element)
    }

    /// Whether anything was posted to this window and not yet delivered.
    pub fn has_posted(&self) -> bool {
        !self.posted.is_empty()
    }

    /// What was posted to this window, leaving none.
    pub fn take_posted(&mut self) -> Vec<Post> {
        std::mem::take(&mut self.posted)
    }
}

impl crate::Realm {
    /// Note that this realm's document shows `frame` in its `iframe`
    /// `element`, on a page whose top-level realm is `top`.
    pub fn shows(&self, engine: &mut Engine, frame: &Realm, element: NodeKey, top: &Realm) {
        let of = Frame {
            realm: frame.id(),
            element,
        };
        self.with_world(engine, |world| {
            match world
                .frames
                .children
                .iter_mut()
                .find(|shown| shown.element == element)
            {
                // Shown before, as an empty document: the frame is the
                // same, the realm showing in it is another.
                Some(shown) => *shown = of,
                None => world.frames.children.push(of),
            }
        });
        frame.with_world(engine, |world| {
            world.frames.parent = Some(Frame {
                realm: self.id(),
                element,
            });
            world.frames.top = Some(top.id());
        });
    }
}

/// The window of the realm `of`, as the realm being acted in may have it:
/// itself, when the two are of one origin, and otherwise a stand-in that
/// takes messages and says little else. A frame never has the real window
/// of another origin.
pub fn reach<'s>(scope: &mut PinScope<'s, '_>, of: u32) -> Local<'s, Object> {
    if interop::reaches(scope, of) {
        return interop::window_in(scope, of);
    }
    let found = {
        let world = interop::world(scope);
        world
            .frames
            .foreign
            .get(&of)
            .map(|kept| interop::local(scope, kept))
    };
    if let Some(found) = found {
        return found;
    }
    let made = foreign(scope, of);
    interop::world_mut(scope)
        .frames
        .foreign
        .insert(of, Global::new(scope, made));
    made
}

/// Make the stand-in for the window of the realm `of`: what web.js makes
/// of a way to post to it, and of the frames that one is under.
fn foreign<'s>(scope: &mut PinScope<'s, '_>, of: u32) -> Local<'s, Object> {
    let (maker, top, parent) = {
        let world = interop::world(scope);
        let maker = world
            .frames
            .stand_in
            .as_ref()
            .map(|kept| interop::local(scope, kept));
        let parent = interop::world_in(scope, of)
            .frames
            .parent
            .map(|frame| frame.realm);
        (maker, world.frames.top, parent)
    };
    let Some(maker) = maker else {
        return v8::Object::new(scope);
    };
    // The frames it is under, as this realm may have those. None for the
    // top frame itself, which web.js takes to be the stand-in's own self;
    // this realm is the top when nothing says otherwise.
    let here = interop::realm(scope);
    let top = match top {
        Some(top) if top == of => None,
        Some(top) => Some(reach(scope, top)),
        None => Some(interop::window(scope)),
    };
    let parent = match parent {
        Some(realm) if realm == here => Some(interop::window(scope)),
        Some(realm) => Some(reach(scope, realm)),
        None => top,
    };
    let parts = v8::Object::new(scope);
    if let Some(parent) = parent {
        let _ = parts.set(scope, interop::name(scope, "parent").cast(), parent.into());
    }
    if let Some(top) = top {
        let _ = parts.set(scope, interop::name(scope, "top").cast(), top.into());
    }
    let post = v8::Function::builder(post_foreign)
        .data(v8::Integer::new_from_unsigned(scope, of).cast())
        .build(scope);
    let Some(post) = post else {
        return v8::Object::new(scope);
    };
    maker
        .call(
            scope,
            interop::undefined(scope),
            &[post.cast(), parts.cast()],
        )
        .and_then(|made| v8::Local::<Object>::try_from(made).ok())
        .unwrap_or_else(|| v8::Object::new(scope))
}

/// `postMessage` on the stand-in for a window: to the frame it stands for.
fn post_foreign<'s, 'i>(
    scope: &mut PinScope<'s, 'i>,
    args: interop::Args<'s>,
    mut rv: interop::Rv<'s>,
) {
    let of = args.data().uint32_value(scope).unwrap_or_default();
    let _ = post(scope, interop::caller(scope), of, args.get(0), args.get(1));
    rv.set(interop::undefined(scope));
}

/// Post `message` from the realm `from` to the window of the realm `to`,
/// as `postMessage` does: a copy of it, with the origin of the frame that
/// posted, for the origin the poster asked for.
pub fn post<'s>(
    scope: &mut PinScope<'s, '_>,
    from: u32,
    to: u32,
    message: Local<'s, Value>,
    target: Local<'s, Value>,
) -> Result<(), Thrown> {
    let origin = interop::world_in(scope, from).origin();
    // `/` is the poster's own origin, as it is to a browser.
    let wanted = if target.is_undefined() {
        "/".to_owned()
    } else {
        interop::to_string(scope, target)?
    };
    if wanted != "*" && wanted != "/" {
        let is_origin = url::Url::parse(&wanted).is_ok_and(|url| {
            url.path() == "/"
                && url.query().is_none()
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none()
        });
        if !is_origin {
            return Err(interop::syntax_error(
                scope,
                format!(
                    "Failed to execute 'postMessage' on 'DOMWindow': Invalid target origin '{wanted}'."
                ),
            ));
        }
    }
    let data = crate::structured_clone::write(
        scope,
        message,
        v8::Array::new(scope, 0).cast(),
        "Failed to execute 'postMessage' on 'DOMWindow': ",
    )?;
    interop::world_in_mut(scope, to).frames.posted.push(Post {
        data,
        origin,
        from,
        for_origin: wanted,
    });
    Ok(())
}
