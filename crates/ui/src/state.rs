use std::cell::RefCell;

/// A value that several event handlers share, made by [`state`].
pub struct State<T: 'static>(&'static RefCell<T>);

impl<T> Clone for State<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for State<T> {}

/// A value that several event handlers can read and change:
///
/// ```ignore
/// let count = state(0);
/// find("#plus").on_click(move || count.update(|n| *n += 1));
/// find("#show").on_click(move || log(count.get()));
/// ```
pub fn state<T: 'static>(value: T) -> State<T> {
    State(Box::leak(Box::new(RefCell::new(value))))
}

impl<T: 'static> State<T> {
    /// The current value.
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.0.borrow().clone()
    }
    /// Replace the value.
    pub fn set(&self, value: T) {
        self.0.replace(value);
    }
    /// Change the value in place, and get what `f` returns.
    pub fn update<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        f(&mut self.0.borrow_mut())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn is_shared() {
        let a = super::state(1);
        let b = a;
        b.update(|n| *n += 1);
        a.set(a.get() * 10);
        assert_eq!(b.get(), 20);
    }
}
