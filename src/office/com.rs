//! Late-bound calls into Office through IDispatch.

use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::DISP_E_EXCEPTION;
use windows::Win32::System::Com::{
    DISPATCH_FLAGS, DISPATCH_METHOD, DISPATCH_PROPERTYGET, DISPATCH_PROPERTYPUT, DISPPARAMS, EXCEPINFO, IDispatch,
};
use windows::Win32::System::Ole::DISPID_PROPERTYPUT;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, GUID, HRESULT, HSTRING, PCWSTR};

use crate::ops::OpError;

const LOCALE_USER_DEFAULT: u32 = 0x400;
const RPC_E_CALL_REJECTED: HRESULT = HRESULT(0x8001_0001_u32 as i32);
const RPC_E_SERVERCALL_RETRYLATER: HRESULT = HRESULT(0x8001_010A_u32 as i32);

/// What Office said went wrong: its error code and its own sentence.
#[derive(Debug)]
pub struct ComError {
    pub code: i32,
    pub text: String,
}

impl From<ComError> for OpError {
    fn from(e: ComError) -> Self {
        let text = e.text.lines().next().unwrap_or("").trim().to_string();
        OpError::Failed(if text.is_empty() { format!("Office reported error 0x{:08X}.", e.code) } else { text })
    }
}

impl From<windows::core::Error> for ComError {
    fn from(e: windows::core::Error) -> Self {
        ComError { code: e.code().0, text: e.message() }
    }
}

pub type ComResult<T> = Result<T, ComError>;

/// An argument: `("", v)` is positional (put those first), `("Name", v)` is named.
pub type Arg<'a> = (&'a str, VARIANT);

pub struct Disp(pub IDispatch);

impl Disp {
    fn invoke(&self, name: &str, flags: DISPATCH_FLAGS, args: Vec<Arg>) -> ComResult<VARIANT> {
        let names: Vec<HSTRING> = std::iter::once(name).chain(args.iter().map(|a| a.0).filter(|n| !n.is_empty())).map(HSTRING::from).collect();
        let ptrs: Vec<PCWSTR> = names.iter().map(|h| PCWSTR(h.as_ptr())).collect();
        let mut ids = vec![0i32; ptrs.len()];
        unsafe { self.0.GetIDsOfNames(&GUID::zeroed(), ptrs.as_ptr(), ptrs.len() as u32, LOCALE_USER_DEFAULT, ids.as_mut_ptr()) }
            .map_err(|e| ComError { code: e.code().0, text: format!("Office has no {name} here.") })?;

        // Named arguments first, then positional ones last-to-first, as IDispatch expects.
        let (positional, named): (Vec<Arg>, Vec<Arg>) = args.into_iter().partition(|a| a.0.is_empty());
        let mut named_ids: Vec<i32> = ids[1..].to_vec();
        let mut values: Vec<VARIANT> = named.into_iter().map(|a| a.1).collect();
        values.extend(positional.into_iter().rev().map(|a| a.1));
        if flags == DISPATCH_PROPERTYPUT {
            named_ids = vec![DISPID_PROPERTYPUT];
        }
        let params = DISPPARAMS {
            rgvarg: values.as_mut_ptr(),
            rgdispidNamedArgs: named_ids.as_mut_ptr(),
            cArgs: values.len() as u32,
            cNamedArgs: named_ids.len() as u32,
        };

        let started = Instant::now();
        loop {
            let mut result = VARIANT::default();
            let mut info = EXCEPINFO::default();
            let r = unsafe {
                self.0.Invoke(ids[0], &GUID::zeroed(), LOCALE_USER_DEFAULT, flags, &params, Some(&mut result), Some(&mut info), None)
            };
            match r {
                Ok(()) => return Ok(result),
                Err(e) if e.code() == DISP_E_EXCEPTION => return Err(take_exception(info)),
                Err(e) if (e.code() == RPC_E_CALL_REJECTED || e.code() == RPC_E_SERVERCALL_RETRYLATER) && started.elapsed() < Duration::from_secs(60) => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    pub fn get(&self, name: &str) -> ComResult<VARIANT> {
        self.invoke(name, DISPATCH_PROPERTYGET | DISPATCH_METHOD, vec![])
    }

    pub fn obj(&self, name: &str) -> ComResult<Disp> {
        Disp::from_variant(&self.get(name)?)
    }

    pub fn int(&self, name: &str) -> ComResult<i32> {
        Ok(i32::try_from(&self.get(name)?)?)
    }

    pub fn string(&self, name: &str) -> ComResult<String> {
        Ok(BSTR::try_from(&self.get(name)?)?.to_string())
    }

    pub fn put(&self, name: &str, value: impl Into<VARIANT>) -> ComResult<()> {
        self.invoke(name, DISPATCH_PROPERTYPUT, vec![("", value.into())]).map(|_| ())
    }

    /// A method. Only DISPATCH_METHOD: with PROPERTYGET too, Word reads some methods (BreakLink)
    /// as properties and silently doesn't run them.
    pub fn call(&self, name: &str, args: Vec<Arg>) -> ComResult<VARIANT> {
        self.invoke(name, DISPATCH_METHOD, args)
    }

    /// An indexed property such as `Worksheet.Range("A1:B2")`.
    pub fn at(&self, name: &str, args: Vec<Arg>) -> ComResult<Disp> {
        Disp::from_variant(&self.invoke(name, DISPATCH_PROPERTYGET | DISPATCH_METHOD, args)?)
    }

    /// `collection.Item(index)`.
    pub fn item(&self, index: impl Into<VARIANT>) -> ComResult<Disp> {
        self.at("Item", vec![("", index.into())])
    }

    pub fn call_obj(&self, name: &str, args: Vec<Arg>) -> ComResult<Disp> {
        Disp::from_variant(&self.call(name, args)?)
    }

    pub fn from_variant(v: &VARIANT) -> ComResult<Disp> {
        Ok(Disp(IDispatch::try_from(v)?))
    }
}

fn take_exception(mut info: EXCEPINFO) -> ComError {
    if let Some(fill) = info.pfnDeferredFillIn {
        let _ = unsafe { fill(&mut info) };
    }
    let text = unsafe {
        drop(ManuallyDrop::take(&mut info.bstrSource));
        drop(ManuallyDrop::take(&mut info.bstrHelpFile));
        ManuallyDrop::take(&mut info.bstrDescription).to_string()
    };
    let code = if info.scode != 0 { info.scode } else { 0x800A_0000_u32 as i32 | i32::from(info.wCode) };
    ComError { code, text }
}
