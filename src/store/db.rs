//! The SQLite boundary. Statements borrow their database and their bound values.
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

type Handle = *mut c_void;
const READONLY: c_int = 1;
const READWRITE: c_int = 2;
const NOFOLLOW: c_int = 0x0100_0000;
const ROW: c_int = 100;
const DONE: c_int = 101;

#[link(name = "sqlite3")]
unsafe extern "C" {
    fn sqlite3_open_v2(
        path: *const c_char,
        db: *mut Handle,
        flags: c_int,
        vfs: *const c_char,
    ) -> c_int;
    fn sqlite3_close(db: Handle) -> c_int;
    fn sqlite3_errmsg(db: Handle) -> *const c_char;
    fn sqlite3_prepare_v2(
        db: Handle,
        sql: *const c_char,
        len: c_int,
        stmt: *mut Handle,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_finalize(stmt: Handle) -> c_int;
    fn sqlite3_bind_int64(stmt: Handle, i: c_int, n: i64) -> c_int;
    fn sqlite3_bind_text(
        stmt: Handle,
        i: c_int,
        p: *const c_char,
        len: c_int,
        free: Option<unsafe extern "C" fn(Handle)>,
    ) -> c_int;
    fn sqlite3_bind_blob(
        stmt: Handle,
        i: c_int,
        p: *const c_void,
        len: c_int,
        free: Option<unsafe extern "C" fn(Handle)>,
    ) -> c_int;
    fn sqlite3_step(stmt: Handle) -> c_int;
    fn sqlite3_column_int64(stmt: Handle, i: c_int) -> i64;
    fn sqlite3_column_type(stmt: Handle, i: c_int) -> c_int;
    fn sqlite3_column_blob(stmt: Handle, i: c_int) -> *const c_void;
    fn sqlite3_column_bytes(stmt: Handle, i: c_int) -> c_int;
}

pub enum Param<'a> {
    Int(i64),
    Text(&'a str),
    Blob(&'a [u8]),
    Null,
}

pub struct Db(Handle);
pub struct Statement<'a>(&'a Db, Handle);

impl Drop for Db {
    fn drop(&mut self) {
        unsafe { sqlite3_close(self.0) };
    }
}

impl Drop for Statement<'_> {
    fn drop(&mut self) {
        unsafe { sqlite3_finalize(self.1) };
    }
}

fn len(n: usize) -> Result<c_int, String> {
    n.try_into().map_err(|_| "SQLite value too large".into())
}

impl Db {
    pub fn open(path: &Path, write: bool) -> Result<Self, String> {
        let path =
            CString::new(path.as_os_str().as_bytes()).map_err(|_| "invalid database path")?;
        let flags = NOFOLLOW | if write { READWRITE } else { READONLY };
        let mut db = Self(ptr::null_mut());
        let rc = unsafe { sqlite3_open_v2(path.as_ptr(), &mut db.0, flags, ptr::null()) };
        db.check(rc)?;
        Ok(db)
    }

    fn check(&self, rc: c_int) -> Result<(), String> {
        if rc == 0 {
            return Ok(());
        }
        // sqlite3_errmsg(NULL) reports allocation failure after a failed open.
        let msg = unsafe { CStr::from_ptr(sqlite3_errmsg(self.0)) };
        Err(format!("SQLite: {}", msg.to_string_lossy()))
    }

    pub fn query<'a>(&'a self, sql: &str, params: &[Param<'a>]) -> Result<Statement<'a>, String> {
        let mut raw = ptr::null_mut();
        self.check(unsafe {
            sqlite3_prepare_v2(
                self.0,
                sql.as_ptr().cast(),
                len(sql.len())?,
                &mut raw,
                ptr::null_mut(),
            )
        })?;
        if raw.is_null() {
            return Err("empty SQL statement".into());
        }
        let stmt = Statement(self, raw);
        for (i, param) in params.iter().enumerate() {
            let i = len(i + 1)?;
            // NULL destructor means SQLITE_STATIC: all slices live through finalize.
            self.check(unsafe {
                match param {
                    Param::Null => continue, // Freshly prepared parameters default to NULL.
                    Param::Int(n) => sqlite3_bind_int64(raw, i, *n),
                    Param::Text(s) => {
                        sqlite3_bind_text(raw, i, s.as_ptr().cast(), len(s.len())?, None)
                    }
                    Param::Blob(b) => {
                        sqlite3_bind_blob(raw, i, b.as_ptr().cast(), len(b.len())?, None)
                    }
                }
            })?;
        }
        Ok(stmt)
    }

    pub fn exec(&self, sql: &str, params: &[Param]) -> Result<(), String> {
        let mut stmt = self.query(sql, params)?;
        while stmt.step()? {}
        Ok(())
    }

    pub fn number(&self, sql: &str) -> Result<Option<i64>, String> {
        self.query(sql, &[])?.next_number()
    }

    pub fn transaction(&self, f: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        self.exec("BEGIN IMMEDIATE", &[])?;
        let result = f().and_then(|()| self.exec("COMMIT", &[]));
        if result.is_err() {
            let _ = self.exec("ROLLBACK", &[]);
        }
        result
    }
}

impl Statement<'_> {
    fn step(&mut self) -> Result<bool, String> {
        match unsafe { sqlite3_step(self.1) } {
            ROW => Ok(true),
            DONE => Ok(false),
            rc => self.0.check(rc).map(|()| false),
        }
    }

    pub fn next_number(&mut self) -> Result<Option<i64>, String> {
        Ok(self
            .step()?
            .then(|| unsafe { sqlite3_column_int64(self.1, 0) }))
    }

    pub fn next_tagged_blob(&mut self) -> Result<Option<(i64, &[u8])>, String> {
        let stmt = self.1;
        Ok(self.next_blob()?.map(|bytes| {
            // The borrowed blob pins the current row. Column 1 is an integer tag.
            (unsafe { sqlite3_column_int64(stmt, 1) }, bytes)
        }))
    }

    pub fn next_blob(&mut self) -> Result<Option<&[u8]>, String> {
        if !self.step()? {
            return Ok(None);
        }
        self.blob(0).map(Some)
    }

    pub(super) fn optional_blob(&self, column: c_int) -> Result<Option<&[u8]>, String> {
        const SQLITE_NULL: c_int = 5;
        if unsafe { sqlite3_column_type(self.1, column) } == SQLITE_NULL {
            return Ok(None);
        }
        self.blob(column).map(Some)
    }

    fn blob(&self, column: c_int) -> Result<&[u8], String> {
        // The borrow prevents stepping or finalizing while the row is in use.
        let p = unsafe { sqlite3_column_blob(self.1, column) };
        if p.is_null() {
            return Err("missing history record".into());
        }
        let size = unsafe { sqlite3_column_bytes(self.1, column) };
        Ok(unsafe { std::slice::from_raw_parts(p.cast(), size as usize) })
    }
}
