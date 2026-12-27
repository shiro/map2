use crate::xkb::XKBTransformer;
use crate::*;
use std::collections::HashMap;

#[derive(Clone, Eq, PartialEq, Hash)]
pub struct TransformerParams {
    pub model: String,
    pub layout: String,
    pub variant: Option<String>,
    pub options: Option<String>,
}

impl TransformerParams {
    pub fn new(
        model: Option<String>,
        layout: Option<String>,
        variant: Option<String>,
        options: Option<String>,
    ) -> Self {
        let default = global::DEFAULT_TRANSFORMER_PARAMS.read().unwrap();
        default.clone().with(model, layout, variant.map(Some), options.map(Some))
    }

    /// Replaces the given parts. A variant belongs to its layout, so another layout without a variant drops it.
    pub fn with(
        self,
        model: Option<String>,
        layout: Option<String>,
        variant: Option<Option<String>>,
        options: Option<Option<String>>,
    ) -> Self {
        let same_layout = layout.as_ref().is_none_or(|l| *l == self.layout);
        Self {
            model: model.unwrap_or(self.model),
            layout: layout.unwrap_or(self.layout),
            variant: variant.unwrap_or(self.variant.filter(|_| same_layout)),
            options: options.unwrap_or(self.options),
        }
    }
}

impl Default for TransformerParams {
    /// `pc105`/`us`, overridden by the standard `XKB_DEFAULT_MODEL`, `XKB_DEFAULT_LAYOUT`, `XKB_DEFAULT_VARIANT` and
    /// `XKB_DEFAULT_OPTIONS` environment variables when they are set and non-empty.
    fn default() -> Self {
        let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        Self {
            model: env("XKB_DEFAULT_MODEL").unwrap_or_else(|| "pc105".to_string()),
            layout: env("XKB_DEFAULT_LAYOUT").unwrap_or_else(|| "us".to_string()),
            variant: env("XKB_DEFAULT_VARIANT"),
            options: env("XKB_DEFAULT_OPTIONS"),
        }
    }
}

pub struct XKBTransformerRegistry {
    registry: Mutex<HashMap<TransformerParams, Weak<XKBTransformer>>>,
}

impl Default for XKBTransformerRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl XKBTransformerRegistry {
    pub fn new() -> Self {
        Self { registry: Mutex::new(HashMap::new()) }
    }

    pub fn get(&self, params: &TransformerParams) -> Result<Arc<XKBTransformer>> {
        let mut registry = self.registry.lock().unwrap();
        let res = registry.get(params);

        match res {
            Some(f) => match f.upgrade() {
                Some(transformer) => Ok(transformer),
                None => {
                    let transformer = Arc::new(XKBTransformer::new(
                        &params.model,
                        &params.layout,
                        params.variant.as_deref(),
                        params.options.clone(),
                    )?);
                    registry.insert(params.clone(), Arc::downgrade(&transformer));
                    Ok(transformer)
                }
            },
            None => {
                let transformer = Arc::new(XKBTransformer::new(
                    &params.model,
                    &params.layout,
                    params.variant.as_deref(),
                    params.options.clone(),
                )?);
                registry.insert(params.clone(), Arc::downgrade(&transformer));
                Ok(transformer)
            }
        }
    }
}

pub static XKB_TRANSFORMER_REGISTRY: std::sync::LazyLock<XKBTransformerRegistry> =
    std::sync::LazyLock::new(XKBTransformerRegistry::new);
