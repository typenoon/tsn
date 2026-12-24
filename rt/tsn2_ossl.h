// tsn2_ossl.h — the natives of node:crypto's ciphers, keys and signatures (lib/node/internal/crypto_keys.ts) over the system's
// OpenSSL 3 (libcrypto.so.3), loaded with dlopen on first use; without it they are "not supported". Included by tsn2_node.h only for
// programs whose link set has "ossl". Keys cross as DER (PKCS#8 / SubjectPublicKeyInfo), binary results as strings of bytes; a cipher
// context is an address as a number, freed by the TypeScript side. A failed call returns null / -1 and leaves OpenSSL's errors queued
// for __tsn2_ossl_error.
#ifndef TSN2_OSSL_H
#define TSN2_OSSL_H
#include <dlfcn.h>
typedef int (*TsnOsslPw)(char *, int, int, void *);
// EC_builtin_curve in OpenSSL's public ec.h. Keep the comment pointer for the array stride.
typedef struct { int nid; const char *comment; } TsnOsslCurve2;
#define TSN2_OSSL_FNS(F) \
  F(unsigned long, ERR_get_error, (void)) F(void, ERR_clear_error, (void)) F(void, ERR_error_string_n, (unsigned long, char *, size_t)) \
  F(const char *, ERR_lib_error_string, (unsigned long)) F(const char *, ERR_reason_error_string, (unsigned long)) \
  F(const void *, EVP_get_cipherbyname, (const char *)) F(const void *, EVP_get_digestbyname, (const char *)) \
  F(int, EVP_CIPHER_get_iv_length, (const void *)) F(int, EVP_CIPHER_get_mode, (const void *)) F(int, EVP_CIPHER_get_nid, (const void *)) \
  F(void *, EVP_CIPHER_fetch, (void *, const char *, const char *)) F(void, EVP_CIPHER_free, (void *)) F(int, EVP_CIPHER_get_flags, (const void *)) \
  F(void, EVP_CIPHER_do_all_sorted, (void (*)(const void *, const char *, const char *, void *), void *)) \
  F(void *, EVP_CIPHER_CTX_new, (void)) F(void, EVP_CIPHER_CTX_free, (void *)) \
  F(int, EVP_CipherInit_ex, (void *, const void *, void *, const uint8_t *, const uint8_t *, int)) \
  F(int, EVP_CIPHER_CTX_ctrl, (void *, int, int, void *)) F(int, EVP_CIPHER_CTX_set_padding, (void *, int)) \
  F(int, EVP_CIPHER_CTX_set_key_length, (void *, int)) \
  F(int, EVP_CipherUpdate, (void *, uint8_t *, int *, const uint8_t *, int)) F(int, EVP_CipherFinal_ex, (void *, uint8_t *, int *)) \
  F(void *, BIO_new_mem_buf, (const void *, int)) F(int, BIO_free, (void *)) \
  F(void *, PEM_read_bio_PrivateKey, (void *, void **, TsnOsslPw, void *)) F(void *, PEM_read_bio_PUBKEY, (void *, void **, TsnOsslPw, void *)) \
  F(void *, PEM_read_bio_X509, (void *, void **, TsnOsslPw, void *)) F(void *, PEM_read_bio_RSAPublicKey, (void *, void **, TsnOsslPw, void *)) \
  F(void *, X509_get_pubkey, (void *)) F(void, X509_free, (void *)) F(void, RSA_free, (void *)) F(int, EVP_PKEY_set1_RSA, (void *, void *)) \
  F(void *, d2i_AutoPrivateKey, (void **, const uint8_t **, long)) F(void *, d2i_PUBKEY, (void **, const uint8_t **, long)) \
  F(void *, d2i_PublicKey, (int, void **, const uint8_t **, long)) \
  F(int, i2d_PUBKEY, (void *, uint8_t **)) F(int, i2d_PrivateKey, (void *, uint8_t **)) F(int, i2d_PublicKey, (void *, uint8_t **)) \
  F(void *, EVP_PKEY2PKCS8, (void *)) F(int, i2d_PKCS8_PRIV_KEY_INFO, (void *, uint8_t **)) F(void, PKCS8_PRIV_KEY_INFO_free, (void *)) \
  F(void *, EVP_PKEY_new, (void)) F(void, EVP_PKEY_free, (void *)) F(int, EVP_PKEY_get_bits, (const void *)) F(int, EVP_PKEY_eq, (const void *, const void *)) \
  F(const char *, EVP_PKEY_get0_type_name, (const void *)) F(int, EVP_PKEY_get_group_name, (const void *, char *, size_t, size_t *)) \
  F(int, EVP_PKEY_get_bn_param, (const void *, const char *, void **)) F(void *, EVP_PKEY_Q_keygen, (void *, const char *, const char *, ...)) \
  F(char *, BN_bn2dec, (const void *)) F(void, BN_free, (void *)) F(void *, BN_bin2bn, (const uint8_t *, int, void *)) F(int, BN_bn2binpad, (const void *, uint8_t *, int)) \
  F(void, CRYPTO_free, (void *, const char *, int)) \
  F(void *, EVP_MD_CTX_new, (void)) F(void, EVP_MD_CTX_free, (void *)) \
  F(int, EVP_DigestSignInit, (void *, void **, const void *, void *, void *)) F(int, EVP_DigestSign, (void *, uint8_t *, size_t *, const uint8_t *, size_t)) \
  F(int, EVP_DigestVerifyInit, (void *, void **, const void *, void *, void *)) F(int, EVP_DigestVerify, (void *, const uint8_t *, size_t, const uint8_t *, size_t)) \
  F(int, EVP_PKEY_CTX_set_rsa_padding, (void *, int)) F(int, EVP_PKEY_CTX_set_rsa_pss_saltlen, (void *, int)) \
  F(void *, ECDSA_SIG_new, (void)) F(void, ECDSA_SIG_free, (void *)) F(void *, d2i_ECDSA_SIG, (void **, const uint8_t **, long)) \
  F(int, i2d_ECDSA_SIG, (const void *, uint8_t **)) F(const void *, ECDSA_SIG_get0_r, (const void *)) F(const void *, ECDSA_SIG_get0_s, (const void *)) \
  F(int, ECDSA_SIG_set0, (void *, void *, void *)) \
  F(void *, EVP_PKEY_CTX_new, (void *, void *)) F(void, EVP_PKEY_CTX_free, (void *)) F(int, EVP_PKEY_derive_init, (void *)) \
  F(int, EVP_PKEY_derive_set_peer, (void *, void *)) F(int, EVP_PKEY_derive, (void *, uint8_t *, size_t *)) \
  F(int, EVP_PKEY_get_octet_string_param, (const void *, const char *, uint8_t *, size_t, size_t *)) F(int, BN_num_bits, (const void *)) \
  F(int, EC_curve_nist2nid, (const char *)) F(int, OBJ_sn2nid, (const char *)) F(void *, EC_KEY_new_by_curve_name, (int)) F(void, EC_KEY_free, (void *)) \
  F(int, EC_KEY_set_public_key_affine_coordinates, (void *, const void *, const void *)) F(int, EC_KEY_set_private_key, (void *, const void *)) \
  F(int, EC_KEY_check_key, (const void *)) F(int, EVP_PKEY_set1_EC_KEY, (void *, void *)) \
  F(void, ERR_new, (void)) F(void, ERR_set_debug, (const char *, int, const char *)) F(void, ERR_set_error, (int, int, const char *, ...))
#define TSN2_OSSL_PTR(ret, name, args) ret (*name) args;
typedef struct {
  int state;   // 0 not tried, 1 loaded, -1 missing
  TSN2_OSSL_FNS(TSN2_OSSL_PTR)
  size_t (*EC_get_builtin_curves)(TsnOsslCurve2 *, size_t);
  const char *(*OBJ_nid2sn)(int);
} TsnOssl2;
#undef TSN2_OSSL_PTR
TSN2_VAR TsnOssl2 tsn2_ossl;

// false: a pending "not supported" error
TSN2_FN bool tsn2_ossl_load(void) {
  TsnOssl2 *o = &tsn2_ossl;
  if (!o->state) {
#ifdef __APPLE__
    static const char *const paths[] = {
      "libcrypto.3.dylib",
      "/opt/homebrew/opt/openssl@3/lib/libcrypto.3.dylib",
      "/opt/homebrew/lib/libcrypto.3.dylib",
      "/usr/local/opt/openssl@3/lib/libcrypto.3.dylib",
      "/usr/local/lib/libcrypto.3.dylib",
    };
    void *h = NULL;
    for (size_t i = 0; i < sizeof paths / sizeof paths[0] && !h; i++) h = dlopen(paths[i], RTLD_NOW | RTLD_LOCAL);
#else
    void *h = dlopen("libcrypto.so.3", RTLD_NOW | RTLD_LOCAL);
#endif
    o->state = h ? 1 : -1;
#define TSN2_OSSL_SYM(ret, name, args) if (h && !(*(void **)(&o->name) = dlsym(h, #name))) o->state = -1;
    TSN2_OSSL_FNS(TSN2_OSSL_SYM)
#undef TSN2_OSSL_SYM
    // A missing enumeration API must not disable unrelated ciphers or signatures.
    if (h) {
      *(void **)(&o->EC_get_builtin_curves) = dlsym(h, "EC_get_builtin_curves");
      *(void **)(&o->OBJ_nid2sn) = dlsym(h, "OBJ_nid2sn");
    }
  }
  if (o->state < 0) { tsn2_unsup("crypto ciphers, keys and signatures without the system's OpenSSL 3 (libcrypto.so.3)"); return false; }
  o->ERR_clear_error();
  return true;
}
static inline bool tsn2_ossl_in(TsnV v, const uint8_t **p, size_t *n) {
  uint8_t *q;
  if (!tsn2_is_bytes(v)) { *p = (const uint8_t *)""; *n = 0; return false; }
  q = tsn2_ta_ptr(tsn2_ta(v)); *n = tsn2_ta_bytes(tsn2_ta(v));
  *p = *n ? q : (const uint8_t *)"";
  return true;
}
TSN2_FN TsnV tsn2_ossl_bytes(const uint8_t *p, size_t n) {
  TsnSB2 b = {0};
  for (size_t i = 0; i < n; i++) tsn2_sb_unit(&b, p[i]);
  return tsn2_sv(tsn2_sb_done(&b));
}
// the queued errors, oldest first, one per line: library number, library, reason, message (tabs between)
TSN2_FN TsnV __tsn2_ossl_error(void) {
  TsnSB2 b = {0};
  unsigned long e;
  while ((e = tsn2_ossl.ERR_get_error())) {
    char m[256], num[32];
    const char *l = tsn2_ossl.ERR_lib_error_string(e), *r = tsn2_ossl.ERR_reason_error_string(e);
    tsn2_ossl.ERR_error_string_n(e, m, sizeof m);
    snprintf(num, sizeof num, "%d\t", (int)((e >> 23) & 0xFF));
    if (b.n) tsn2_sb_unit(&b, '\n');
    tsn2_sb_cs(&b, num); tsn2_sb_cs(&b, l ? l : ""); tsn2_sb_unit(&b, '\t'); tsn2_sb_cs(&b, r ? r : ""); tsn2_sb_unit(&b, '\t'); tsn2_sb_cs(&b, m);
  }
  return tsn2_sv(tsn2_sb_done(&b));
}

// ---- ciphers ----
enum {
  TSN2_EVP_GCM = 6, TSN2_EVP_NID_CHACHA = 1018, TSN2_EVP_SET_IVLEN = 9, TSN2_EVP_GET_TAG = 0x10, TSN2_EVP_SET_TAG = 0x11,
  TSN2_EVP_TLS_MULTIBLOCK = 0x400000,   // EVP_CIPH_FLAG_TLS1_1_MULTIBLOCK: a TLS record cipher, no Cipheriv use
};
// a cipher's kind: 0 plain, 1 GCM, 2 ChaCha20-Poly1305, 3 one this file does not do (CCM, OCB, XTS, SIV, key wrap)
TSN2_FN int tsn2_ossl_kind(const void *c) {
  int m = tsn2_ossl.EVP_CIPHER_get_mode(c);
  if (tsn2_ossl.EVP_CIPHER_get_nid(c) == TSN2_EVP_NID_CHACHA) return 2;
  return m == TSN2_EVP_GCM ? 1 : m >= 0 && m <= 5 ? 0 : 3;
}
// a cipher's kind by name: -1 unknown, else as tsn2_ossl_kind
TSN2_FN TsnV __tsn2_ossl_cipher_kind(TsnV name) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  char *s = tsn2_str_cstr(tsn2_s(name)); const void *c = tsn2_ossl.EVP_get_cipherbyname(s); free(s);
  return c ? tsn2_num(tsn2_ossl_kind(c)) : tsn2_num(-1);
}
// One cipher of EVP_CIPHER_do_all_sorted: its names (from, to: the aliases of the cipher), lower case, when this file's
// Cipheriv / Decipheriv can do the cipher — the table it walks is the built-in methods' (a provider's implementation has to
// be fetchable by the name: without the legacy provider, bf-* / rc4 / des-* are in the table but their first call fails, as
// in Node, so they are no ciphers to offer), mode 0-5 or GCM / ChaCha20-Poly1305, and no TLS record cipher. The names go
// into the TsnSB2, a '\n' before each but the first (duplicates stay: the caller drops them).
TSN2_FN void tsn2_ossl_cipher_name_each(const void *c, const char *from, const char *to, void *arg) {
  TsnSB2 *b = (TsnSB2 *)arg;
  if (!c || tsn2_ossl_kind(c) == 3 || (tsn2_ossl.EVP_CIPHER_get_flags(c) & TSN2_EVP_TLS_MULTIBLOCK)) return;
  const char *names[2] = {from, to};
  for (int i = 0; i < 2; i++) {
    const char *s = names[i];
    if (!s || !*s) continue;
    void *f = tsn2_ossl.EVP_CIPHER_fetch(NULL, s, NULL);
    if (!f) continue;
    tsn2_ossl.EVP_CIPHER_free(f);
    if (b->n) tsn2_sb_unit(b, '\n');
    for (; *s; s++) tsn2_sb_unit(b, *s >= 'A' && *s <= 'Z' ? (uint8_t)(*s + 32) : (uint8_t)*s);
  }
}
// the names of the ciphers this file can do, lower case, '\n' between: getCiphers' set, aliases included as in Node; its
// order is OpenSSL's
TSN2_FN TsnV __tsn2_ossl_cipher_names(void) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  TsnSB2 b = {0};
  tsn2_ossl.EVP_CIPHER_do_all_sorted(tsn2_ossl_cipher_name_each, &b);
  tsn2_ossl.ERR_clear_error();   // (the fetches of the ciphers no provider has)
  return tsn2_sv(tsn2_sb_done(&b));
}
// getCurves uses OpenSSL's case-sensitive short names. The set depends on the loaded library.
TSN2_FN TsnV __tsn2_ossl_curve_names(void) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  TsnOssl2 *o = &tsn2_ossl;
  if (!o->EC_get_builtin_curves || !o->OBJ_nid2sn) {
    tsn2_unsup("crypto.getCurves without OpenSSL curve enumeration");
    return TSN2_UNDEF;
  }
  TsnSB2 b = {0};
  size_t count = o->EC_get_builtin_curves(NULL, 0);
  if (count) {
    TsnOsslCurve2 *curves = (TsnOsslCurve2 *)calloc(count, sizeof *curves);
    if (!curves) tsn2_oom();
    size_t n = o->EC_get_builtin_curves(curves, count);
    for (size_t i = 0; i < n && i < count; i++) {
      const char *name = o->OBJ_nid2sn(curves[i].nid);
      if (!name || !*name) continue;
      if (b.n) tsn2_sb_unit(&b, '\n');
      tsn2_sb_cs(&b, name);
    }
    free(curves);
  }
  return tsn2_sv(tsn2_sb_done(&b));
}
// a context (its address): -1 a bad iv, -2 a bad key length, null an OpenSSL error. iv: null for none
TSN2_FN TsnV __tsn2_ossl_cipher_new(TsnV encrypt, TsnV name, TsnV kind, TsnV key, TsnV iv) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  TsnOssl2 *o = &tsn2_ossl;
  char *s = tsn2_str_cstr(tsn2_s(name)); const void *c = o->EVP_get_cipherbyname(s); free(s);
  const uint8_t *kp, *ip; size_t kn, in; int enc = tsn2_truthy(encrypt), k = tsn2_node_int(kind);
  bool has = tsn2_ossl_in(iv, &ip, &in);
  tsn2_ossl_in(key, &kp, &kn);
  int want = o->EVP_CIPHER_get_iv_length(c);
  if (!has && want) return tsn2_num(-1);
  if (has && (k ? in == 0 || in > 0x7FFFFFFF || (k == 2 && in > 12) : in != (size_t)want)) return tsn2_num(-1);
  if (kn > 0x7FFFFFFF) return tsn2_num(-2);
  void *x = o->EVP_CIPHER_CTX_new();
  if (!x || o->EVP_CipherInit_ex(x, c, NULL, NULL, NULL, enc) != 1) { if (x) o->EVP_CIPHER_CTX_free(x); return TSN2_NULL; }
  if (k && o->EVP_CIPHER_CTX_ctrl(x, TSN2_EVP_SET_IVLEN, (int)in, NULL) != 1) { o->EVP_CIPHER_CTX_free(x); return tsn2_num(-1); }
  if (o->EVP_CIPHER_CTX_set_key_length(x, (int)kn) != 1) { o->EVP_CIPHER_CTX_free(x); return tsn2_num(-2); }
  if (o->EVP_CipherInit_ex(x, NULL, NULL, kp, has ? ip : NULL, enc) != 1) { o->EVP_CIPHER_CTX_free(x); return TSN2_NULL; }
  return tsn2_num((double)(uintptr_t)x);
}
static inline void *tsn2_ossl_h(TsnV v) { return (void *)(uintptr_t)tsn2_d(v); }
TSN2_FN TsnV __tsn2_ossl_cipher_free(TsnV h) { tsn2_ossl.EVP_CIPHER_CTX_free(tsn2_ossl_h(h)); return TSN2_UNDEF; }
// in → out (at least 64 bytes longer): the bytes written, -1 on error; out null: associated data
TSN2_FN TsnV __tsn2_ossl_cipher_update(TsnV h, TsnV in, TsnV out) {
  tsn2_ossl.ERR_clear_error();
  const uint8_t *ip, *op; size_t in_n, on; int n = 0; bool has = tsn2_ossl_in(out, &op, &on);
  tsn2_ossl_in(in, &ip, &in_n);
  if (in_n > 0x7FFFFF00 || (has && on < in_n + 64)) return tsn2_num(-1);
  return tsn2_num(tsn2_ossl.EVP_CipherUpdate(tsn2_ossl_h(h), has ? (uint8_t *)op : NULL, &n, ip, (int)in_n) == 1 ? n : -1);
}
TSN2_FN TsnV __tsn2_ossl_cipher_final(TsnV h, TsnV out) {
  tsn2_ossl.ERR_clear_error();
  const uint8_t *op; size_t on; int n = 0;
  if (!tsn2_ossl_in(out, &op, &on) || on < 64) return tsn2_num(-1);
  return tsn2_num(tsn2_ossl.EVP_CipherFinal_ex(tsn2_ossl_h(h), (uint8_t *)op, &n) == 1 ? n : -1);
}
// the authentication tag: read into buf (encryption, after final) or set from it
TSN2_FN TsnV __tsn2_ossl_cipher_tag(TsnV h, TsnV buf, TsnV set) {
  const uint8_t *p; size_t n;
  if (!tsn2_ossl_in(buf, &p, &n)) return TSN2_FALSE;
  return tsn2_ossl.EVP_CIPHER_CTX_ctrl(tsn2_ossl_h(h), tsn2_truthy(set) ? TSN2_EVP_SET_TAG : TSN2_EVP_GET_TAG, (int)n, (void *)p) == 1 ? TSN2_TRUE : TSN2_FALSE;
}
TSN2_FN TsnV __tsn2_ossl_cipher_padding(TsnV h, TsnV on) { return tsn2_ossl.EVP_CIPHER_CTX_set_padding(tsn2_ossl_h(h), tsn2_truthy(on)) == 1 ? TSN2_TRUE : TSN2_FALSE; }

// ---- keys ----
typedef struct { const uint8_t *p; size_t n; } TsnOsslPass2;
TSN2_FN int tsn2_ossl_pw(char *buf, int size, int rw, void *u) {
  TsnOsslPass2 *w = (TsnOsslPass2 *)u; (void)rw;
  if (!w->p || w->n > (size_t)size) return -1;
  memcpy(buf, w->p, w->n);
  return (int)w->n;
}
// a key as DER: i2d into a string
#define TSN2_OSSL_I2D(f, x) ({ int n_ = (f)((x), NULL); TsnV r_ = TSN2_NULL; if (n_ > 0) { uint8_t *b_ = (uint8_t *)malloc((size_t)n_), *q_ = b_; if ((f)((x), &q_) == n_) r_ = tsn2_ossl_bytes(b_, (size_t)n_); memset(b_, 0, (size_t)n_); free(b_); } r_; })
TSN2_FN TsnV tsn2_ossl_key_der(void *k, bool priv) {
  if (!priv) return TSN2_OSSL_I2D(tsn2_ossl.i2d_PUBKEY, k);
  void *p8 = tsn2_ossl.EVP_PKEY2PKCS8(k);
  if (!p8) return TSN2_NULL;
  TsnV r = TSN2_OSSL_I2D(tsn2_ossl.i2d_PKCS8_PRIV_KEY_INFO, p8);
  tsn2_ossl.PKCS8_PRIV_KEY_INFO_free(p8);
  return r;
}
// (priv: PKCS#8, or SubjectPublicKeyInfo where a public JWK was given for a private key: the operation's own error then)
TSN2_FN void *tsn2_ossl_key_of(TsnV der, bool priv) {
  const uint8_t *p, *q; size_t n; tsn2_ossl_in(der, &p, &n); q = p;
  void *k = priv ? tsn2_ossl.d2i_AutoPrivateKey(NULL, &p, (long)n) : NULL;
  if (!k) { if (priv) tsn2_ossl.ERR_clear_error(); k = tsn2_ossl.d2i_PUBKEY(NULL, &q, (long)n); }
  return k;
}
// a key from a program (PEM, or DER of the given type) as PKCS#8 (priv) or SubjectPublicKeyInfo; a public key also from a
// certificate or a private key. null: an error
TSN2_FN TsnV __tsn2_ossl_key_read(TsnV data, TsnV pem, TsnV type, TsnV pass, TsnV priv_) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  TsnOssl2 *o = &tsn2_ossl;
  const uint8_t *p; size_t n; tsn2_ossl_in(data, &p, &n);
  TsnOsslPass2 w = {0}; if (pass != TSN2_UNDEF && !tsn2_ossl_in(pass, &w.p, &w.n)) w.p = NULL;
  bool priv = tsn2_truthy(priv_); void *k = NULL;
  if (n > 0x7FFFFFFF) return TSN2_NULL;
  if (!tsn2_truthy(pem)) {
    char *t = tsn2_str_cstr(tsn2_s(type)); const uint8_t *q = p;
    k = priv || !strcmp(t, "pkcs8") || !strcmp(t, "sec1") ? o->d2i_AutoPrivateKey(NULL, &q, (long)n) : !strcmp(t, "pkcs1") ? o->d2i_PublicKey(6 /* RSA */, NULL, &q, (long)n) : NULL;
    if (!k && !priv && !strcmp(t, "spki")) { q = p; k = o->d2i_PUBKEY(NULL, &q, (long)n); }
    if (!k && !priv && !strcmp(t, "pkcs1")) { o->ERR_clear_error(); q = p; k = o->d2i_AutoPrivateKey(NULL, &q, (long)n); }
    free(t);
  } else {
    char *t = (char *)malloc(n + 1); memcpy(t, p, n); t[n] = 0;
    void *b = o->BIO_new_mem_buf(p, (int)n);
    if (!priv && strstr(t, "-----BEGIN CERTIFICATE-----")) { void *x = o->PEM_read_bio_X509(b, NULL, tsn2_ossl_pw, &w); if (x) { k = o->X509_get_pubkey(x); o->X509_free(x); } }
    else if (!priv && strstr(t, "-----BEGIN RSA PUBLIC KEY-----")) {
      void *r = o->PEM_read_bio_RSAPublicKey(b, NULL, tsn2_ossl_pw, &w);
      if (r) { k = o->EVP_PKEY_new(); if (k && o->EVP_PKEY_set1_RSA(k, r) != 1) { o->EVP_PKEY_free(k); k = NULL; } o->RSA_free(r); }
    } else if (!priv && !strstr(t, "PRIVATE KEY-----")) k = o->PEM_read_bio_PUBKEY(b, NULL, tsn2_ossl_pw, &w);
    else k = o->PEM_read_bio_PrivateKey(b, NULL, tsn2_ossl_pw, &w);
    o->BIO_free(b); memset(t, 0, n); free(t);
  }
  if (!k) return TSN2_NULL;
  o->ERR_clear_error();
  TsnV r = tsn2_ossl_key_der(k, priv); o->EVP_PKEY_free(k);
  return r;
}
// the public half of a private key
TSN2_FN TsnV __tsn2_ossl_key_public(TsnV der) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  void *k = tsn2_ossl_key_of(der, true); if (!k) return TSN2_NULL;
  TsnV r = tsn2_ossl_key_der(k, false); tsn2_ossl.EVP_PKEY_free(k); return r;
}
// "type\tbits\tcurve\texponent"
TSN2_FN TsnV __tsn2_ossl_key_info(TsnV der, TsnV priv) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  TsnOssl2 *o = &tsn2_ossl; void *k = tsn2_ossl_key_of(der, tsn2_truthy(priv)); if (!k) return TSN2_NULL;
  TsnSB2 b = {0}; char t[80] = ""; size_t tn = 0; void *e = NULL; const char *ty = o->EVP_PKEY_get0_type_name(k);
  tsn2_sb_cs(&b, ty ? ty : ""); snprintf(t, sizeof t, "\t%d\t", o->EVP_PKEY_get_bits(k)); tsn2_sb_cs(&b, t);
  if (ty && !strcmp(ty, "EC") && o->EVP_PKEY_get_group_name(k, t, sizeof t, &tn) == 1) tsn2_sb_cs(&b, t);
  tsn2_sb_unit(&b, '\t');
  if (ty && !strncmp(ty, "RSA", 3) && o->EVP_PKEY_get_bn_param(k, "e", &e) == 1) { char *d = o->BN_bn2dec(e); if (d) { tsn2_sb_cs(&b, d); o->CRYPTO_free(d, "", 0); } o->BN_free(e); }
  o->EVP_PKEY_free(k); o->ERR_clear_error();
  return tsn2_sv(tsn2_sb_done(&b));
}
// the type-specific encoding (PKCS#1, SEC1)
TSN2_FN TsnV __tsn2_ossl_key_traditional(TsnV der, TsnV priv) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  void *k = tsn2_ossl_key_of(der, tsn2_truthy(priv)); if (!k) return TSN2_NULL;
  TsnV r = tsn2_truthy(priv) ? TSN2_OSSL_I2D(tsn2_ossl.i2d_PrivateKey, k) : TSN2_OSSL_I2D(tsn2_ossl.i2d_PublicKey, k);
  tsn2_ossl.EVP_PKEY_free(k); return r;
}
// whether two keys have the same public half
TSN2_FN TsnV __tsn2_ossl_key_equal(TsnV a, TsnV b, TsnV priv) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  void *x = tsn2_ossl_key_of(a, tsn2_truthy(priv)), *y = tsn2_ossl_key_of(b, tsn2_truthy(priv));
  bool r = x && y && tsn2_ossl.EVP_PKEY_eq(x, y) == 1;
  if (x) tsn2_ossl.EVP_PKEY_free(x);
  if (y) tsn2_ossl.EVP_PKEY_free(y);
  return r ? TSN2_TRUE : TSN2_FALSE;
}
// a new private key: RSA of `bits`, EC on `curve`, or the type alone
TSN2_FN TsnV __tsn2_ossl_key_gen(TsnV type, TsnV bits, TsnV curve) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  char *t = tsn2_str_cstr(tsn2_s(type)), *c = tsn2_str_cstr(tsn2_s(curve));
  void *k = !strcmp(t, "RSA") ? tsn2_ossl.EVP_PKEY_Q_keygen(NULL, NULL, t, (size_t)tsn2_tonum(bits)) : !strcmp(t, "EC") ? tsn2_ossl.EVP_PKEY_Q_keygen(NULL, NULL, t, c) : tsn2_ossl.EVP_PKEY_Q_keygen(NULL, NULL, t);
  free(t); free(c);
  if (!k) return TSN2_NULL;
  TsnV r = tsn2_ossl_key_der(k, true); tsn2_ossl.EVP_PKEY_free(k); return r;
}

// ---- signatures ----
TSN2_FN TsnV __tsn2_ossl_digest_known(TsnV name) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  char *s = tsn2_str_cstr(tsn2_s(name)); bool r = tsn2_ossl.EVP_get_digestbyname(s) != NULL; free(s);
  return r ? TSN2_TRUE : TSN2_FALSE;
}
// digest, padding, salt: undefined for the key type's own. p1363: (EC)DSA signatures as r || s
TSN2_FN bool tsn2_ossl_sig_init(void *m, void *k, bool sign, TsnV digest, TsnV padding, TsnV salt) {
  TsnOssl2 *o = &tsn2_ossl; const void *md = NULL; void *px = NULL;
  if (digest != TSN2_UNDEF) { char *s = tsn2_str_cstr(tsn2_s(digest)); md = o->EVP_get_digestbyname(s); free(s); }
  if ((sign ? o->EVP_DigestSignInit : o->EVP_DigestVerifyInit)(m, &px, md, NULL, k) != 1) return false;
  const char *ty = o->EVP_PKEY_get0_type_name(k);
  if (!ty || strncmp(ty, "RSA", 3)) return true;
  if (padding != TSN2_UNDEF && o->EVP_PKEY_CTX_set_rsa_padding(px, tsn2_node_int(padding)) != 1) return false;
  return salt == TSN2_UNDEF || o->EVP_PKEY_CTX_set_rsa_pss_saltlen(px, tsn2_node_int(salt)) == 1;
}
static inline bool tsn2_ossl_is_ec(void *k) { const char *t = tsn2_ossl.EVP_PKEY_get0_type_name(k); return t && !strcmp(t, "EC"); }
// an Ed25519 / Ed448 key with no private half: OpenSSL 3.0.2 signs with a null private key (a crash); 3.5 refuses it with
// PROV_R_NOT_A_PRIVATE_KEY, which is queued here instead (Node 24: ERR_OSSL_NOT_A_PRIVATE_KEY)
static inline bool tsn2_ossl_ecx_public_only(void *k) {
  TsnOssl2 *o = &tsn2_ossl; const char *t = o->EVP_PKEY_get0_type_name(k); size_t n = 0;
  if (!t || (strcmp(t, "ED25519") && strcmp(t, "ED448"))) return false;
  if (o->EVP_PKEY_get_octet_string_param(k, "priv", NULL, 0, &n) == 1 && n) return false;
  o->ERR_clear_error(); o->ERR_new(); o->ERR_set_debug(__FILE__, __LINE__, "tsn2_ossl_sign");
  o->ERR_set_error(57 /* ERR_LIB_PROV */, 221 /* PROV_R_NOT_A_PRIVATE_KEY */, NULL);
  return true;
}
TSN2_FN TsnV __tsn2_ossl_sign(TsnV der, TsnV digest, TsnV data, TsnV padding, TsnV salt, TsnV p1363) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  TsnOssl2 *o = &tsn2_ossl; const uint8_t *p; size_t n, sn = 0; TsnV r = TSN2_NULL; tsn2_ossl_in(data, &p, &n);
  void *k = tsn2_ossl_key_of(der, true); if (!k) return TSN2_NULL;
  void *m = o->EVP_MD_CTX_new();
  // (after the init: a wrong digest is the error first, as in Node 24)
  if (tsn2_ossl_sig_init(m, k, true, digest, padding, salt) && !tsn2_ossl_ecx_public_only(k) && o->EVP_DigestSign(m, NULL, &sn, p, n) == 1) {
    uint8_t *s = (uint8_t *)malloc(sn + 1);
    if (o->EVP_DigestSign(m, s, &sn, p, n) == 1) {
      if (tsn2_truthy(p1363) && tsn2_ossl_is_ec(k)) {
        const uint8_t *q = s; void *g = o->d2i_ECDSA_SIG(NULL, &q, (long)sn); int w = (o->EVP_PKEY_get_bits(k) + 7) / 8; uint8_t *rs = (uint8_t *)malloc((size_t)w * 2);
        if (g && o->BN_bn2binpad(o->ECDSA_SIG_get0_r(g), rs, w) == w && o->BN_bn2binpad(o->ECDSA_SIG_get0_s(g), rs + w, w) == w) r = tsn2_ossl_bytes(rs, (size_t)w * 2);
        if (g) o->ECDSA_SIG_free(g);
        free(rs);
      } else r = tsn2_ossl_bytes(s, sn);
    }
    free(s);
  }
  o->EVP_MD_CTX_free(m); o->EVP_PKEY_free(k);
  return r;
}
// true / false; null: the key or the options are wrong
TSN2_FN TsnV __tsn2_ossl_verify(TsnV der, TsnV digest, TsnV data, TsnV sig, TsnV padding, TsnV salt, TsnV p1363) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  TsnOssl2 *o = &tsn2_ossl; const uint8_t *p, *s; size_t n, sn; TsnV r = TSN2_NULL; uint8_t *conv = NULL; tsn2_ossl_in(data, &p, &n); tsn2_ossl_in(sig, &s, &sn);
  void *k = tsn2_ossl_key_of(der, false); if (!k) return TSN2_NULL;
  void *m = o->EVP_MD_CTX_new();
  if (tsn2_ossl_sig_init(m, k, false, digest, padding, salt)) {
    r = TSN2_FALSE;
    bool ok = true;
    if (tsn2_truthy(p1363) && tsn2_ossl_is_ec(k)) {
      size_t w = (size_t)(o->EVP_PKEY_get_bits(k) + 7) / 8; ok = sn == 2 * w;
      if (ok) {
        void *g = o->ECDSA_SIG_new(); o->ECDSA_SIG_set0(g, o->BN_bin2bn(s, (int)w, NULL), o->BN_bin2bn(s + w, (int)w, NULL));
        int dn = o->i2d_ECDSA_SIG(g, NULL);
        if (dn > 0) { conv = (uint8_t *)malloc((size_t)dn); uint8_t *q = conv; o->i2d_ECDSA_SIG(g, &q); s = conv; sn = (size_t)dn; } else ok = false;
        o->ECDSA_SIG_free(g);
      }
    }
    if (ok && o->EVP_DigestVerify(m, s, sn, p, n) == 1) r = TSN2_TRUE;
  }
  free(conv); o->EVP_MD_CTX_free(m); o->EVP_PKEY_free(k);
  return r;
}

// ---- key agreement (crypto.diffieHellman of two KeyObjects): the shared secret of a private key (PKCS#8) and a peer's public key
// (SubjectPublicKeyInfo) as a string of bytes; null with OpenSSL's errors queued
TSN2_FN TsnV __tsn2_ossl_derive(TsnV priv, TsnV pub) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  TsnOssl2 *o = &tsn2_ossl; TsnV r = TSN2_NULL; size_t n = 0;
  void *k = tsn2_ossl_key_of(priv, true); if (!k) return TSN2_NULL;
  void *peer = tsn2_ossl_key_of(pub, false); if (!peer) { o->EVP_PKEY_free(k); return TSN2_NULL; }
  void *c = o->EVP_PKEY_CTX_new(k, NULL);
  if (c && o->EVP_PKEY_derive_init(c) == 1 && o->EVP_PKEY_derive_set_peer(c, peer) == 1 && o->EVP_PKEY_derive(c, NULL, &n) == 1) {
    uint8_t *b = (uint8_t *)malloc(n + 1);
    if (o->EVP_PKEY_derive(c, b, &n) == 1) r = tsn2_ossl_bytes(b, n);
    memset(b, 0, n); free(b);
  }
  if (c) o->EVP_PKEY_CTX_free(c);
  o->EVP_PKEY_free(peer); o->EVP_PKEY_free(k);
  return r;
}

// ---- JWK (crypto_keys.ts builds the RSA and OKP keys' DER itself) ----
// one parameter of a key by OpenSSL's name ("n", "rsa-factor1", "qx", "priv", "pub", ...): an integer as big-endian bytes, at
// least `pad` of them (0: its own length), or (pad -1) an octet string parameter. null: the key has none
TSN2_FN TsnV __tsn2_ossl_key_param(TsnV der, TsnV priv, TsnV name, TsnV pad) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  TsnOssl2 *o = &tsn2_ossl; TsnV r = TSN2_NULL; size_t n = 0; int w = tsn2_node_int(pad);
  void *k = tsn2_ossl_key_of(der, tsn2_truthy(priv)); if (!k) return TSN2_NULL;
  char *s = tsn2_str_cstr(tsn2_s(name));
  if (w < 0) {
    if (o->EVP_PKEY_get_octet_string_param(k, s, NULL, 0, &n) == 1) {
      uint8_t *b = (uint8_t *)malloc(n + 1);
      if (o->EVP_PKEY_get_octet_string_param(k, s, b, n, &n) == 1) r = tsn2_ossl_bytes(b, n);
      memset(b, 0, n); free(b);
    }
  } else {
    void *bn = NULL;
    if (o->EVP_PKEY_get_bn_param(k, s, &bn) == 1) {
      int m = (o->BN_num_bits(bn) + 7) / 8; if (m < w) m = w;
      uint8_t *b = (uint8_t *)malloc((size_t)m + 1);
      if (o->BN_bn2binpad(bn, b, m) == m) r = tsn2_ossl_bytes(b, (size_t)m);
      memset(b, 0, (size_t)m); free(b); o->BN_free(bn);
    }
  }
  free(s); o->EVP_PKEY_free(k); o->ERR_clear_error();
  return r;
}
// an EC key from a JWK's curve name (NIST or OpenSSL's short name) and big-endian x, y (and d, or null): PKCS#8 with d, else
// SubjectPublicKeyInfo. -1: an unknown curve; null: not a valid key (a point not on the curve, d out of range or not x, y's)
TSN2_FN TsnV __tsn2_ossl_ec_key(TsnV curve, TsnV x, TsnV y, TsnV d) {
  if (!tsn2_ossl_load()) return TSN2_UNDEF;
  TsnOssl2 *o = &tsn2_ossl; TsnV r = TSN2_NULL; const uint8_t *p; size_t n;
  char *c = tsn2_str_cstr(tsn2_s(curve)); int nid = o->EC_curve_nist2nid(c); if (!nid) nid = o->OBJ_sn2nid(c); free(c);
  if (!nid) { o->ERR_clear_error(); return tsn2_num(-1); }
  void *ec = o->EC_KEY_new_by_curve_name(nid); if (!ec) { o->ERR_clear_error(); return TSN2_NULL; }
  tsn2_ossl_in(x, &p, &n); void *bx = o->BN_bin2bn(p, (int)n, NULL);
  tsn2_ossl_in(y, &p, &n); void *by = o->BN_bin2bn(p, (int)n, NULL);
  void *bd = NULL; if (tsn2_ossl_in(d, &p, &n)) bd = o->BN_bin2bn(p, (int)n, NULL);
  bool ok = bx && by && o->EC_KEY_set_public_key_affine_coordinates(ec, bx, by) == 1;
  if (ok && bd) ok = o->EC_KEY_set_private_key(ec, bd) == 1 && o->EC_KEY_check_key(ec) == 1;
  if (ok) {
    void *k = o->EVP_PKEY_new();
    if (k && o->EVP_PKEY_set1_EC_KEY(k, ec) == 1) r = tsn2_ossl_key_der(k, bd != NULL);
    if (k) o->EVP_PKEY_free(k);
  }
  if (bx) o->BN_free(bx);
  if (by) o->BN_free(by);
  if (bd) o->BN_free(bd);
  o->EC_KEY_free(ec); o->ERR_clear_error();
  return r;
}
#endif
