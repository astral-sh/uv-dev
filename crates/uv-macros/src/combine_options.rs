use proc_macro2::TokenStream;
use quote::{ToTokens, format_ident, quote, quote_spanned};
use syn::spanned::Spanned;
use syn::{Attribute, Data, DataStruct, DeriveInput, Error, Expr, Fields, Ident, Result};

fn combine_attribute(attrs: &[Attribute]) -> Result<Option<&Attribute>> {
    let mut attrs = attrs.iter().filter(|attr| attr.path().is_ident("combine"));
    let first = attrs.next();
    if let Some(duplicate) = attrs.next() {
        return Err(Error::new_spanned(duplicate, "duplicate combine attribute"));
    }
    Ok(first)
}

pub(crate) fn derive_impl(input: &DeriveInput) -> Result<TokenStream> {
    let name = &input.ident;
    let Data::Struct(DataStruct {
        fields: Fields::Named(fields),
        ..
    }) = &input.data
    else {
        return Err(Error::new_spanned(
            name,
            "CombineOptions requires a struct with named fields",
        ));
    };

    let shared = if let Some(attr) = combine_attribute(&input.attrs)? {
        let key = attr.parse_args::<Ident>()?;
        if key != "share" {
            return Err(Error::new_spanned(key, "expected `share`"));
        }
        true
    } else {
        false
    };

    let mut functions = Vec::new();
    let mut assignments = Vec::new();
    for field in &fields.named {
        let Some(ident) = &field.ident else {
            return Err(Error::new_spanned(field, "expected a named field"));
        };
        let ty = &field.ty;
        let method = format_ident!("merge_{}", ident);
        let Some(attr) = combine_attribute(&field.attrs)? else {
            return Err(Error::new_spanned(
                ident,
                "declare the merge policy with #[combine(function)]",
            ));
        };
        let function = match attr.parse_args::<Expr>()? {
            Expr::Assign(assign) => match (*assign.left, *assign.right) {
                (Expr::Path(key), Expr::Path(owner)) if key.path.is_ident("policy_from") => {
                    quote_spanned!(ident.span()=> #owner::#method)
                }
                _ => return Err(Error::new_spanned(attr, "expected `policy_from = Schema`")),
            },
            expr => expr.into_token_stream(),
        };
        let span = function.span();
        let callable = if shared {
            functions.push(quote_spanned! {span=>
                #[inline]
                pub(crate) fn #method(higher: #ty, lower: #ty) -> #ty {
                    (#function)(higher, lower)
                }
            });
            quote! { Self::#method }
        } else {
            function
        };
        assignments.push(quote_spanned! {span=>
            #ident: (#callable)(self.#ident, lower.#ident)
        });
    }

    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    let exports = shared.then(|| {
        quote! {
            impl #impl_generics #name #type_generics #where_clause {
                #(#functions)*
            }
        }
    });
    Ok(quote! {
        #exports
        impl #impl_generics crate::Combine for #name #type_generics #where_clause {
            fn combine(self, lower: Self) -> Self {
                Self {
                    #(#assignments),*
                }
            }
        }
    })
}
