// tsn2_lib2.h — more built-ins (w-v2lib round 2): Object.is / create / defineProperty / defineProperties /
// getOwnPropertyDescriptors / getOwnPropertyNames, Reflect.defineProperty, Array.prototype flatMap / reduceRight /
// copyWithin / toReversed / toSorted / toSpliced / with / keys / values / entries, BigInt (the global function and
// BigInt.prototype), String.raw, String.prototype.isWellFormed / toWellFormed, Number.prototype.toExponential,
// Error.captureStackTrace (frameless), URI functions, the iteration protocol. Included last by tsn2.h (after tsn2_exc.h).
#ifndef TSN2_LIB2_H
#define TSN2_LIB2_H

// ---- property descriptors (ToPropertyDescriptor / ValidateAndApplyPropertyDescriptor, ECMA-262 6.2.6, 10.1.6.3) ----
#define TSN2_D_VAL 1
#define TSN2_D_W 2
#define TSN2_D_GET 4
#define TSN2_D_SET 8
#define TSN2_D_E 16
#define TSN2_D_C 32
typedef struct { uint8_t has; bool w, e, c; TsnV value, get, set; } TsnDesc2;
TSN2_VAR TsnStr2 *tsn2_dk_value; TSN2_VAR TsnStr2 *tsn2_dk_writable; TSN2_VAR TsnStr2 *tsn2_dk_enumerable; TSN2_VAR TsnStr2 *tsn2_dk_configurable; TSN2_VAR TsnStr2 *tsn2_dk_get; TSN2_VAR TsnStr2 *tsn2_dk_set;

TSN2_VAR uint64_t tsn2_desc_pep;
TSN2_VAR TsnHC2 *tsn2_desc_phc;
TSN2_VAR bool tsn2_desc_pok;
TSN2_FN __attribute__((noinline)) bool tsn2_desc_proto_check(void) {
  TsnObj2 *p = tsn2_object_proto;
  if (!p) return false;
  TsnHC2 *ph = p->hc;
  bool ok = ph->kind == TSN2_K_PLAIN && !ph->proto && !(ph->oflags & TSN2_HC_DICT)
    && tsn2_hc_find(ph, tsn2_dk_enumerable) < 0 && tsn2_hc_find(ph, tsn2_dk_configurable) < 0
    && tsn2_hc_find(ph, tsn2_dk_value) < 0 && tsn2_hc_find(ph, tsn2_dk_writable) < 0
    && tsn2_hc_find(ph, tsn2_dk_get) < 0 && tsn2_hc_find(ph, tsn2_dk_set) < 0;
  tsn2_desc_phc = ph; tsn2_desc_pep = tsn2_proto_epoch; tsn2_desc_pok = ok;
  return ok;
}
static inline bool tsn2_desc_proto_clean(void) {
  if (__builtin_expect(tsn2_object_proto && tsn2_object_proto->hc == tsn2_desc_phc && tsn2_proto_epoch == tsn2_desc_pep, 1))
    return tsn2_desc_pok;
  return tsn2_desc_proto_check();
}
// Invalid descriptors must never run user code to format the TypeError.
TSN2_FN TSN2_RCOLD void tsn2_bad_accessor(TsnV v, bool getter) {
  const char *head = getter ? "Getter must be a function: " : "Setter must be a function: ";
  if (tsn2_isobj(v) && tsn2_hc_find(tsn2_o(v)->hc, tsn2_iname("toString")) >= 0)
    tsn2_throw_type2("%s%s", head, "[object Object]");
  else tsn2_raise_type_v(head, v, "", false);
}
TSN2_FN __attribute__((noinline, cold)) TsnDesc2 tsn2_to_desc_slow(TsnV d) {
  TsnDesc2 r = {0};
  r.value = r.get = r.set = TSN2_UNDEF;
  if (!tsn2_isobj(d)) { tsn2_throw_type_r("Property description must be an object: %s", tsn2_str_cstr(tsn2_tostr_s(d))); return r; }
  if (tsn2_has(d, tsn2_sv(tsn2_dk_enumerable))) { if (tsn2_pend) return r; r.has |= TSN2_D_E; r.e = tsn2_truthy(tsn2_getk(d, tsn2_dk_enumerable)); if (tsn2_pend) return r; }
  if (tsn2_pend) return r;
  if (tsn2_has(d, tsn2_sv(tsn2_dk_configurable))) { if (tsn2_pend) return r; r.has |= TSN2_D_C; r.c = tsn2_truthy(tsn2_getk(d, tsn2_dk_configurable)); if (tsn2_pend) return r; }
  if (tsn2_pend) return r;
  if (tsn2_has(d, tsn2_sv(tsn2_dk_value))) { if (tsn2_pend) return r; r.has |= TSN2_D_VAL; r.value = tsn2_getk(d, tsn2_dk_value); if (tsn2_pend) return r; }
  if (tsn2_pend) return r;
  if (tsn2_has(d, tsn2_sv(tsn2_dk_writable))) { if (tsn2_pend) return r; r.has |= TSN2_D_W; r.w = tsn2_truthy(tsn2_getk(d, tsn2_dk_writable)); if (tsn2_pend) return r; }
  if (tsn2_pend) return r;
  if (tsn2_has(d, tsn2_sv(tsn2_dk_get))) {
    if (tsn2_pend) return r;
    r.has |= TSN2_D_GET; r.get = tsn2_getk(d, tsn2_dk_get);
    if (tsn2_pend) return r;
    if (r.get != TSN2_UNDEF && !tsn2_iscallable(r.get)) { tsn2_bad_accessor(r.get, true); return r; }
  }
  if (tsn2_pend) return r;
  if (tsn2_has(d, tsn2_sv(tsn2_dk_set))) {
    if (tsn2_pend) return r;
    r.has |= TSN2_D_SET; r.set = tsn2_getk(d, tsn2_dk_set);
    if (tsn2_pend) return r;
    if (r.set != TSN2_UNDEF && !tsn2_iscallable(r.set)) { tsn2_bad_accessor(r.set, false); return r; }
  }
  if (tsn2_pend) return r;
  if ((r.has & (TSN2_D_GET | TSN2_D_SET)) && (r.has & (TSN2_D_VAL | TSN2_D_W)))
    tsn2_throw_type_r("%s", "Invalid property descriptor. Cannot both specify accessors and a value or writable attribute, #<Object>");
  return r;
}
// ToPropertyDescriptor fast path: for a plain non-dict object whose prototype is null or clean Object.prototype (no descriptor keys,
// guarded by tsn2_proto_epoch), walk its own keys directly instead of 6 tsn2_has + prototype-chain lookups (yaml NodeBase calls
// Object.defineProperty(this, NODE_TYPE, { value }) per AST node; REPORT-v2v1 2.8).
TSN2_FN TsnDesc2 tsn2_to_desc(TsnV d) {
  if (__builtin_expect(!tsn2_isobj(d), 0)) return tsn2_to_desc_slow(d);
  TsnObj2 *o = tsn2_o(d); TsnHC2 *h = o->hc;
  if (__builtin_expect(h->kind != TSN2_K_PLAIN || (h->oflags & TSN2_HC_DICT) || h->nkeys > 16
      || (h->proto && (h->proto != tsn2_object_proto || !tsn2_desc_proto_clean())), 0))
    return tsn2_to_desc_slow(d);
  TsnDesc2 r = {0};
  r.value = r.get = r.set = TSN2_UNDEF;
  uint32_t n = h->nkeys;
  for (uint32_t i = 0; i < n; i++) {
    TsnStr2 *k = h->keys[i];
    if (k == tsn2_dk_value) {
      if (tsn2_hc_attr(h, i) & TSN2_A_ACC) return tsn2_to_desc_slow(d);
      r.has |= TSN2_D_VAL; r.value = *tsn2_slot(o, i);
    } else if (k == tsn2_dk_writable) {
      if (tsn2_hc_attr(h, i) & TSN2_A_ACC) return tsn2_to_desc_slow(d);
      r.has |= TSN2_D_W; r.w = tsn2_truthy(*tsn2_slot(o, i));
    } else if (k == tsn2_dk_enumerable) {
      if (tsn2_hc_attr(h, i) & TSN2_A_ACC) return tsn2_to_desc_slow(d);
      r.has |= TSN2_D_E; r.e = tsn2_truthy(*tsn2_slot(o, i));
    } else if (k == tsn2_dk_configurable) {
      if (tsn2_hc_attr(h, i) & TSN2_A_ACC) return tsn2_to_desc_slow(d);
      r.has |= TSN2_D_C; r.c = tsn2_truthy(*tsn2_slot(o, i));
    } else if (k == tsn2_dk_get) {
      if (tsn2_hc_attr(h, i) & TSN2_A_ACC) return tsn2_to_desc_slow(d);
      r.has |= TSN2_D_GET; r.get = *tsn2_slot(o, i);
    } else if (k == tsn2_dk_set) {
      if (tsn2_hc_attr(h, i) & TSN2_A_ACC) return tsn2_to_desc_slow(d);
      r.has |= TSN2_D_SET; r.set = *tsn2_slot(o, i);
    }
  }
  if (__builtin_expect((r.has & (TSN2_D_GET | TSN2_D_SET)) != 0, 0)) {
    if ((r.has & TSN2_D_GET) && r.get != TSN2_UNDEF && !tsn2_iscallable(r.get)) { tsn2_bad_accessor(r.get, true); return r; }
    if ((r.has & TSN2_D_SET) && r.set != TSN2_UNDEF && !tsn2_iscallable(r.set)) { tsn2_bad_accessor(r.set, false); return r; }
    if (r.has & (TSN2_D_VAL | TSN2_D_W))
      tsn2_throw_type_r("%s", "Invalid property descriptor. Cannot both specify accessors and a value or writable attribute, #<Object>");
  }
  return r;
}
// FromPropertyDescriptor. The defineProperty trap can observe which fields were supplied.
TSN2_FN TsnV tsn2_from_desc(const TsnDesc2 *d) {
  TsnObj2 *r = tsn2_new_plain(4);
  if (d->has & TSN2_D_VAL) tsn2_obj_addkey_p(r, tsn2_dk_value, d->value);
  if (d->has & TSN2_D_W) tsn2_obj_addkey_p(r, tsn2_dk_writable, tsn2_bool(d->w));
  if (d->has & TSN2_D_GET) tsn2_obj_addkey_p(r, tsn2_dk_get, d->get);
  if (d->has & TSN2_D_SET) tsn2_obj_addkey_p(r, tsn2_dk_set, d->set);
  if (d->has & TSN2_D_E) tsn2_obj_addkey_p(r, tsn2_dk_enumerable, tsn2_bool(d->e));
  if (d->has & TSN2_D_C) tsn2_obj_addkey_p(r, tsn2_dk_configurable, tsn2_bool(d->c));
  return tsn2_ov(r);
}

// tsn2_own_desc returns a complete descriptor. An accessor has no own writable field,
// even when Object.prototype supplies one.
TSN2_FN TsnV tsn2_desc_writable(TsnV cur) {
  int j = tsn2_own_data(tsn2_o(cur), tsn2_dk_writable);
  return j < 0 ? TSN2_UNDEF : *tsn2_slot(tsn2_o(cur), (uint32_t)j);
}

// Proxy [[Set]] must consult the target after a truthy trap. It may itself be a proxy.
TSN2_FN bool tsn2_proxy_check_set(TsnV target, TsnStr2 *k, TsnV v) {
  TsnV cur = tsn2_own_desc(target, k);
  if (tsn2_pend) return false;
  if (cur == TSN2_UNDEF || tsn2_getk(cur, tsn2_dk_configurable) == TSN2_TRUE) return true;
  TsnV w = tsn2_desc_writable(cur);
  if (w == TSN2_FALSE && !tsn2_samevalue(v, tsn2_getk(cur, tsn2_dk_value)))
    tsn2_key_error(k, "'set' on proxy: trap returned truish for property '%s' which exists in the proxy target as a non-configurable and non-writable data property with a different value");
  else if (w == TSN2_UNDEF && tsn2_getk(cur, tsn2_dk_set) == TSN2_UNDEF)
    tsn2_key_error(k, "'set' on proxy: trap returned truish for property '%s' which exists in the proxy target as a non-configurable and non-writable accessor property without a setter");
  return !tsn2_pend;
}

// Proxy [[GetOwnProperty]] and [[DefineOwnProperty]] check the target *after* the trap. cur is the
// complete descriptor made by tsn2_own_desc. Only its own fields count, even if Object.prototype has others.
TSN2_FN bool tsn2_proxy_check_desc(TsnStr2 *k, TsnV cur, bool ext, const TsnDesc2 *d, bool define) {
  const char *err = NULL;
  const char *incompatible = "'getOwnPropertyDescriptor' on proxy: trap returned descriptor for property '%s' that is incompatible with the existing property in the proxy target";
  if (cur == TSN2_UNDEF && !ext) {
    err = define ? "'defineProperty' on proxy: trap returned truish for adding property '%s'  to the non-extensible proxy target"
                 : incompatible;
  } else if (cur == TSN2_UNDEF || tsn2_getk(cur, tsn2_dk_configurable) == TSN2_TRUE) {
    if ((d->has & TSN2_D_C) && !d->c)
      err = define ? "'defineProperty' on proxy: trap returned truish for defining non-configurable property '%s' which is either non-existent or configurable in the proxy target"
                   : "'getOwnPropertyDescriptor' on proxy: trap reported non-configurability for property '%s' which is either non-existent or configurable in the proxy target";
  } else {
    bool bad = ((d->has & TSN2_D_C) && d->c) ||
               ((d->has & TSN2_D_E) && tsn2_bool(d->e) != tsn2_getk(cur, tsn2_dk_enumerable));
    TsnV w = tsn2_desc_writable(cur);
    if (w == TSN2_UNDEF) {
      bad |= (d->has & (TSN2_D_VAL | TSN2_D_W)) ||
             ((d->has & TSN2_D_GET) && d->get != tsn2_getk(cur, tsn2_dk_get)) ||
             ((d->has & TSN2_D_SET) && d->set != tsn2_getk(cur, tsn2_dk_set));
    } else {
      bool writable = w == TSN2_TRUE;
      if (d->has & (TSN2_D_GET | TSN2_D_SET)) bad = true;
      if (!writable)
        bad |= ((d->has & TSN2_D_W) && d->w) ||
               ((d->has & TSN2_D_VAL) && !tsn2_samevalue(d->value, tsn2_getk(cur, tsn2_dk_value)));
      if (writable && (d->has & TSN2_D_W) && !d->w)
        err = define ? "'defineProperty' on proxy: trap returned truish for defining non-configurable property '%s' which cannot be non-writable, unless there exists a corresponding non-configurable, non-writable own property of the target object."
                     : "'getOwnPropertyDescriptor' on proxy: trap reported non-configurable and non-writable for property '%s' which is non-configurable, writable in the proxy target";
    }
    if (bad)
      err = define ? "'defineProperty' on proxy: trap returned truish for adding property '%s'  that is incompatible with the existing property in the proxy target"
                   : incompatible;
  }
  if (err) tsn2_key_error(k, err);
  return !err;
}

TSN2_FN TsnV tsn2_proxy_trap_desc(TsnV target, TsnV handler, TsnV trap, TsnStr2 *k) {
  TsnV result = tsn2_call(trap, handler, 2, (TsnV[]){target, tsn2_keyv(k)});
  if (tsn2_pend) return TSN2_UNDEF;
  if (result != TSN2_UNDEF && !tsn2_isobj(result)) {
    tsn2_key_error(k, "'getOwnPropertyDescriptor' on proxy: trap returned neither object nor undefined for property '%s'");
    return TSN2_UNDEF;
  }
  TsnV cur = tsn2_own_desc(target, k);
  if (tsn2_pend) return TSN2_UNDEF;
  if (result == TSN2_UNDEF) {
    if (cur == TSN2_UNDEF) return TSN2_UNDEF;
    if (tsn2_getk(cur, tsn2_dk_configurable) == TSN2_FALSE)
      tsn2_key_error(k, "'getOwnPropertyDescriptor' on proxy: trap returned undefined for property '%s' which is non-configurable in the proxy target");
    else if (!tsn2_is_extensible_v(target) && !tsn2_pend)
      tsn2_key_error(k, "'getOwnPropertyDescriptor' on proxy: trap returned undefined for property '%s' which exists in the non-extensible proxy target");
    return TSN2_UNDEF;
  }
  bool ext = tsn2_is_extensible_v(target);
  if (tsn2_pend) return TSN2_UNDEF;
  TsnDesc2 d = tsn2_to_desc(result);
  if (tsn2_pend) return TSN2_UNDEF;
  // CompletePropertyDescriptor. tsn2_to_desc initialized absent fields to false or undefined.
  d.has |= TSN2_D_E | TSN2_D_C;
  d.has |= (d.has & (TSN2_D_GET | TSN2_D_SET)) ? TSN2_D_GET | TSN2_D_SET : TSN2_D_VAL | TSN2_D_W;
  return tsn2_proxy_check_desc(k, cur, ext, &d, false) ? tsn2_from_desc(&d) : TSN2_UNDEF;
}

TSN2_FN void tsn2_redefine_fail(TsnStr2 *k) { tsn2_key_error(k, "Cannot redefine property: %s"); }
// [[DefineOwnProperty]] of an ordinary object (throws on failure: every caller is DefinePropertyOrThrow or reports false
// itself after this returns false — `thr` false makes failures return false instead)
TSN2_FN TSN2_RCOLD bool tsn2_arr_define_len(TsnV ov, TsnStr2 *k, const TsnDesc2 *d, bool acc_desc, bool thr) {
  TsnArr2 *a = (TsnArr2 *)tsn2_o(ov);
  bool ro = (a->hc->oflags & TSN2_HC_FROZEN) || tsn2_arr_lenro(a);
  if (acc_desc || ((d->has & TSN2_D_C) && d->c) || ((d->has & TSN2_D_E) && d->e) || ((d->has & TSN2_D_W) && d->w && ro)) { if (thr) tsn2_redefine_fail(k); return false; }
  if (d->has & TSN2_D_VAL) {
    double nd = tsn2_tonum(d->value); uint32_t n = (uint32_t)nd;
    if (tsn2_pend) return false;
    if ((double)n != nd) { tsn2_raise(TSN2_E_RANGE, "Invalid array length"); return false; }
    if (n != a->len) {
      if (ro) { if (thr) tsn2_redefine_fail(k); return false; }
      uint32_t at = 0; int r = (a->hc->oflags & TSN2_HC_INTEG) ? tsn2_arr_len_set_fails(a, n, &at) : 0;
      if (r) { if (thr) tsn2_arr_fail(r, at); return false; }
      tsn2_arr_setlen(ov, n); a = (TsnArr2 *)tsn2_o(ov);
    }
  }
  if ((d->has & TSN2_D_W) && !d->w && !ro) tsn2_arr_lenro_set(a);
  return true;
}
TSN2_FN bool tsn2_define_own(TsnV ov, TsnStr2 *k, const TsnDesc2 *d, bool thr) {
  tsn2_ctr_note(ov, 3);
  TsnObj2 *o = tsn2_o(ov);
  if (o->hc->kind == TSN2_K_PROXY) {
    TsnProxy2 *p = (TsnProxy2 *)o;
    TsnV target = p->target, handler = p->handler;
    TsnV trap = tsn2_proxy_trap(p, "defineProperty");
    if (tsn2_pend) return false;
    if (trap == TSN2_UNDEF) return tsn2_define_own(target, k, d, thr);
    TsnV result = tsn2_call(trap, handler, 3, (TsnV[]){target, tsn2_keyv(k), tsn2_from_desc(d)});
    if (tsn2_pend) return false;
    if (!tsn2_truthy(result)) {
      if (thr) tsn2_key_error(k, "'defineProperty' on proxy: trap returned falsish for property '%s'");
      return false;
    }
    TsnV cur = tsn2_own_desc(target, k);
    if (tsn2_pend) return false;
    bool ext = tsn2_is_extensible_v(target);
    return !tsn2_pend && tsn2_proxy_check_desc(k, cur, ext, d, true);
  }
  if (tsn2_key_private(k)) { tsn2_unsup("defineProperty of a private name"); return false; }
  bool acc_desc = d->has & (TSN2_D_GET | TSN2_D_SET), data_desc = d->has & (TSN2_D_VAL | TSN2_D_W);
  if (o->hc->kind == TSN2_K_BYTES) {
    // TypedArray [[DefineOwnProperty]] (10.4.5.4), including forwarding receivers.
    int index = tsn2_bytes_has(o, k);
    if (index == 0) {
      if (thr) tsn2_throw_type_r("%s", "Invalid typed array index");
      return false;
    }
    if (index == 1) {
      if (acc_desc || ((d->has & TSN2_D_C) && !d->c) || ((d->has & TSN2_D_E) && !d->e) || ((d->has & TSN2_D_W) && !d->w)) {
        if (thr) tsn2_redefine_fail(k);
        return false;
      }
      if (d->has & TSN2_D_VAL) tsn2_bytes_set(ov, tsn2_index_key(k), d->value);
      return !tsn2_pend;
    }
  }
  if (o->hc->kind == TSN2_K_ARRAY) {
    TsnArr2 *a = (TsnArr2 *)o;
    int64_t i = tsn2_index_key(k);
    if (k == tsn2_k_length) return tsn2_arr_define_len(ov, k, d, acc_desc, thr);   // ArraySetLength: the value, then writable: false (read-only length: the element-attribute entry's lenro; true again is refused)
    if (i >= 0) {
      // elements are enumerable data properties; writable / configurable per element (tsn2_integ.h: tsn2_arr_eattr)
      if (i >= 0xFFFFFFFFll) { tsn2_unsup("an array index past 2^32 - 2"); return false; }
      bool exists = i < a->len && tsn2_arr_get(a, i) != TSN2_HOLE;
      uint8_t na;
      if (exists) {
        uint8_t cur = tsn2_arr_eattr(a, (uint32_t)i);
        if (cur & TSN2_A_NOCONF) {   // ValidateAndApplyPropertyDescriptor's refusals
          bool bad = ((d->has & TSN2_D_C) && d->c) || ((d->has & TSN2_D_E) && !d->e) || acc_desc ||
                     ((cur & TSN2_A_RO) && (((d->has & TSN2_D_W) && d->w) || ((d->has & TSN2_D_VAL) && !tsn2_samevalue(d->value, tsn2_arr_get(a, i)))));
          if (bad) { if (thr) tsn2_redefine_fail(k); return false; }
        }
        na = cur;
        if (d->has & TSN2_D_W) na = (uint8_t)(d->w ? na & ~TSN2_A_RO : na | TSN2_A_RO);
        if (d->has & TSN2_D_C) na = (uint8_t)(d->c ? na & ~TSN2_A_NOCONF : na | TSN2_A_NOCONF);
        if ((d->has & TSN2_D_E) && !d->e) { tsn2_unsup("an array element that is not enumerable"); return false; }
      } else {
        if ((a->hc->oflags & TSN2_HC_NOEXT) || (i >= a->len && tsn2_arr_lenro(a))) {
          if (!thr) return false;
          tsn2_throw_type_r("Cannot define property %s, object is not extensible", tsn2_str_cstr(k));
          return false;
        }
        na = (uint8_t)(((d->has & TSN2_D_W) && d->w ? 0 : TSN2_A_RO) | ((d->has & TSN2_D_C) && d->c ? 0 : TSN2_A_NOCONF));
        if (!acc_desc && !((d->has & TSN2_D_E) && d->e)) { tsn2_unsup("an array element that is not enumerable"); return false; }
      }
      if (acc_desc) { tsn2_unsup("an array element that is an accessor (getter / setter)"); return false; }
      if (d->has & TSN2_D_VAL) { if (i >= a->len) tsn2_arr_setlen_p(a, (uint32_t)i + 1); tsn2_arr_put(a, i, d->value); }
      else if (!exists) { if (i >= a->len) tsn2_arr_setlen_p(a, (uint32_t)i + 1); tsn2_arr_put(a, i, TSN2_UNDEF); }
      // (the bits the class flags give are kept there; what is left is the element's own)
      uint32_t f = a->hc->oflags;
      uint8_t own = (uint8_t)(na & ~(f & TSN2_HC_FROZEN ? TSN2_A_RO | TSN2_A_NOCONF : f & TSN2_HC_SEALED ? TSN2_A_NOCONF : 0));
      if (own || (f & TSN2_HC_EATTR)) tsn2_arr_eattr_set(a, (uint32_t)i, own);
      return true;
    }
  }
  if (o->hc->kind == TSN2_K_FUNC && k == tsn2_k_prototype) { tsn2_fn_lazy(ov); o = tsn2_o(ov); }
  int j = tsn2_hc_find(o->hc, k);
  uint8_t at; TsnV cur;
  uint8_t vat = TSN2_A_RO | TSN2_A_NOENUM;   // a virtual name / length of a function: configurable until it is sealed
  if (o->hc->oflags & TSN2_HC_SEALED) vat |= TSN2_A_NOCONF;
  if (j < 0 && o->hc->kind == TSN2_K_FUNC && k == tsn2_k_name) {
    // a function's name is kept outside the slots until it is redefined: { writable: false, enumerable: false, configurable: true }
    const char *nm = ((TsnFn2 *)o)->name;
    cur = tsn2_sv(tsn2_str_utf8(nm ? nm : "", nm ? strlen(nm) : 0)); at = vat;
    j = -2;
  } else if (j < 0 && o->hc->kind == TSN2_K_FUNC && k == tsn2_k_length) {
    cur = tsn2_num(tsn2_fn_len((TsnFn2 *)o)); at = vat;   // tsn2_fnlen.h
    j = -2;
  } else if (j < 0) {
    if (!tsn2_is_extensible(ov)) {
      if (!thr) return false;
      tsn2_throw_noext(k, true);
      return false;
    }
    uint8_t a = 0; TsnV v;
    if (acc_desc) { a |= TSN2_A_ACC; v = tsn2_acc_new(d->get, d->set); }
    else { v = d->value; if (!((d->has & TSN2_D_W) && d->w)) a |= TSN2_A_RO; }
    if (!((d->has & TSN2_D_E) && d->e)) a |= TSN2_A_NOENUM;
    if (!((d->has & TSN2_D_C) && d->c)) a |= TSN2_A_NOCONF;
    tsn2_obj_addkey_a(ov, k, v, a);
    return true;
  } else { at = tsn2_hc_attr(o->hc, (uint32_t)j); cur = *tsn2_slot(o, (uint32_t)j); }
  bool is_acc = at & TSN2_A_ACC;
  if (at & TSN2_A_NOCONF) {
    bool bad = ((d->has & TSN2_D_C) && d->c) || ((d->has & TSN2_D_E) && d->e != !(at & TSN2_A_NOENUM)) ||
               (acc_desc && !is_acc) || (data_desc && is_acc);
    if (!bad && !is_acc && (at & TSN2_A_RO))
      bad = ((d->has & TSN2_D_W) && d->w) || ((d->has & TSN2_D_VAL) && !tsn2_samevalue(d->value, cur));
    if (!bad && is_acc)
      bad = ((d->has & TSN2_D_GET) && d->get != tsn2_acc(cur)->get) || ((d->has & TSN2_D_SET) && d->set != tsn2_acc(cur)->set);
    if (bad) { if (thr) tsn2_redefine_fail(k); return false; }
  }
  uint8_t a = at & (TSN2_A_NOENUM | TSN2_A_NOCONF); TsnV v;
  if (acc_desc) {
    a |= TSN2_A_ACC;
    TsnV g = is_acc ? tsn2_acc(cur)->get : TSN2_UNDEF, s = is_acc ? tsn2_acc(cur)->set : TSN2_UNDEF;
    if (d->has & TSN2_D_GET) g = d->get;
    if (d->has & TSN2_D_SET) s = d->set;
    v = tsn2_acc_new(g, s);
  } else if (is_acc && data_desc) {
    v = d->value; if (!((d->has & TSN2_D_W) && d->w)) a |= TSN2_A_RO;
  } else if (is_acc) {
    a |= TSN2_A_ACC; v = cur;
  } else {
    v = d->has & TSN2_D_VAL ? d->value : cur;
    if ((d->has & TSN2_D_W) ? !d->w : (at & TSN2_A_RO)) a |= TSN2_A_RO;
  }
  if (d->has & TSN2_D_E) a = (uint8_t)(d->e ? a & ~TSN2_A_NOENUM : a | TSN2_A_NOENUM);
  if (d->has & TSN2_D_C) a = (uint8_t)(d->c ? a & ~TSN2_A_NOCONF : a | TSN2_A_NOCONF);
  if (j == -2) {
    // a sealed function's virtual name / length cannot become a key (the object is not extensible); the descriptor was
    // checked against the non-configurable one above, so this is the "nothing changes" case (true is the spec's answer)
    if (o->hc->oflags & TSN2_HC_SEALED) return true;
    tsn2_obj_addkey_a(ov, k, v, a);
  } else tsn2_def_own(ov, k, v, a);
  return true;
}
// OrdinarySetWithOwnDescriptor: update an existing writable data property with { value }.
// Only a new property gets all three attributes set to true (CreateDataProperty).
TSN2_FN bool tsn2_proxy_put_on_receiver(TsnV recv, TsnStr2 *k, TsnV v, bool thr) {
  TsnV cur = tsn2_own_desc(recv, k);
  if (tsn2_pend) return false;
  TsnDesc2 d = { .has = TSN2_D_VAL, .value = v, .get = TSN2_UNDEF, .set = TSN2_UNDEF };
  if (cur == TSN2_UNDEF) {
    d.has |= TSN2_D_W | TSN2_D_E | TSN2_D_C;
    d.w = d.e = d.c = true;
  } else if (tsn2_desc_writable(cur) != TSN2_TRUE) {
    if (thr) tsn2_redefine_fail(k);
    return false;
  }
  return tsn2_define_own(recv, k, &d, thr);
}
TSN2_NATIVE(tsn2_object_defprop) {
  TSN2_UNUSED; TsnV o = TSN2_ARG(0);
  if (!tsn2_isobj(o)) { tsn2_throw_type_r("%s", "Object.defineProperty called on non-object"); return TSN2_UNDEF; }
  TsnStr2 *k = tsn2_key(TSN2_ARG(1)); if (tsn2_pend) return TSN2_UNDEF;
  TsnDesc2 d = tsn2_to_desc(TSN2_ARG(2)); if (tsn2_pend) return TSN2_UNDEF;
  tsn2_define_own(o, k, &d, true);
  return tsn2_pend ? TSN2_UNDEF : o;
}
TSN2_NATIVE(tsn2_reflect_defprop) {
  TSN2_UNUSED; TsnV o = TSN2_ARG(0);
  if (!tsn2_isobj(o)) { tsn2_throw_type_r("%s", "Reflect.defineProperty called on non-object"); return TSN2_UNDEF; }
  TsnStr2 *k = tsn2_key(TSN2_ARG(1)); if (tsn2_pend) return TSN2_UNDEF;
  TsnDesc2 d = tsn2_to_desc(TSN2_ARG(2)); if (tsn2_pend) return TSN2_UNDEF;
  return tsn2_bool(tsn2_define_own(o, k, &d, false));
}
// ObjectDefineProperties: all descriptors are read first, then applied in order
TSN2_FN TsnV tsn2_define_props(TsnV o, TsnV props) {
  if (tsn2_nullish(props)) { tsn2_throw_type_r("%s", "Cannot convert undefined or null to object"); return TSN2_UNDEF; }
  if (!tsn2_isobj(props)) return o;
  TsnV keys = tsn2_all_own_keys(props);
  if (tsn2_pend) return TSN2_UNDEF;
  TsnArr2 *ka = tsn2_arr(keys);
  uint32_t n = 0, cap = ka->len + 1;
  TsnStr2 **ks = (TsnStr2 **)malloc(sizeof(TsnStr2 *) * cap);
  // the descriptors' values / getters / setters stay alive while later getters run (may collect)
  TsnDesc2 *ds = (TsnDesc2 *)calloc(cap, sizeof(TsnDesc2));
  TSN2_TMP_ROOTS((TsnV *)(void *)ds, cap * sizeof(TsnDesc2) / sizeof(TsnV));
  for (uint32_t i = 0; i < ka->len; i++) {
    TsnStr2 *k = tsn2_key(tsn2_arr_get(ka, i));
    int e = tsn2_own_prop_enum(props, k);
    if (tsn2_pend) break;
    if (e != 2) continue;
    TsnV desc = tsn2_getk(props, k);
    if (tsn2_pend) break;
    ks[n] = k; ds[n] = tsn2_to_desc(desc); n++;
    if (tsn2_pend) break;
  }
  for (uint32_t i = 0; i < n && !tsn2_pend; i++) tsn2_define_own(o, ks[i], &ds[i], true);
  free(ks); free(ds);
  return tsn2_pend ? TSN2_UNDEF : o;
}
TSN2_NATIVE(tsn2_object_defprops) {
  TSN2_UNUSED; TsnV o = TSN2_ARG(0);
  if (!tsn2_isobj(o)) { tsn2_throw_type_r("%s", "Object.defineProperties called on non-object"); return TSN2_UNDEF; }
  return tsn2_define_props(o, TSN2_ARG(1));
}
// Object.create(proto, properties): w-v2syn's Object.create (tsn2_integ_lib.h) for the prototype, then ObjectDefineProperties
TSN2_NATIVE(tsn2_object_create_props) {
  TSN2_UNUSED;
  if (__builtin_expect(argc > 0 && argv[0] == TSN2_NULL && (argc <= 1 || argv[1] == TSN2_UNDEF), 1))
    return tsn2_ov(tsn2_obj_alloc(tsn2_hc_nullroot()));
  TsnV o = tsn2_object_create(self_, t, argc ? 1 : 0, argv);
  if (tsn2_pend) return TSN2_UNDEF;
  if (argc > 1 && argv[1] != TSN2_UNDEF) return tsn2_define_props(o, argv[1]);
  return o;
}
TSN2_NATIVE(tsn2_object_is) { TSN2_UNUSED; return tsn2_bool(tsn2_samevalue(TSN2_ARG(0), TSN2_ARG(1))); }
TSN2_NATIVE(tsn2_object_gopds) {
  TSN2_UNUSED; TsnV v = TSN2_ARG(0);
  if (tsn2_nullish(v)) { tsn2_throw_type_r("%s", "Cannot convert undefined or null to object"); return TSN2_UNDEF; }
  TsnV r = tsn2_ov(tsn2_new_plain(8));
  if (!tsn2_isobj(v)) return tsn2_unsup("Object.getOwnPropertyDescriptors of a primitive");
  TsnV keys = tsn2_all_own_keys(v);
  if (tsn2_pend) return TSN2_UNDEF;
  TsnArr2 *ka = tsn2_arr(keys);
  for (uint32_t i = 0; i < ka->len; i++) {
    TsnStr2 *k = tsn2_key(tsn2_arr_get(ka, i));
    TsnV d = tsn2_own_desc(v, k);
    if (tsn2_pend) return TSN2_UNDEF;
    if (d != TSN2_UNDEF) tsn2_def_own(r, k, d, 0);
  }
  return r;
}
TSN2_NATIVE(tsn2_object_gopn) {
  TSN2_UNUSED; TsnV v = TSN2_ARG(0);
  if (tsn2_nullish(v)) { tsn2_throw_type_r("%s", "Cannot convert undefined or null to object"); return TSN2_UNDEF; }
  if (tsn2_isstr(v)) {
    TsnV r = tsn2_enum_own(v, 0); tsn2_arr_push1(r, tsn2_sv(tsn2_k_length)); return r;
  }
  if (!tsn2_isobj(v)) return tsn2_new_arr(0, NULL);
  return tsn2_own_keys(v);
}

// ---- Array.prototype ----
TSN2_NATIVE(tsn2_arr_copywithin) {
  // (an array with an integrity level or element attributes: the generic steps, whose [[Set]]s check them)
  if (__builtin_expect(!tsn2_isarr(t) || (tsn2_o(t)->hc->oflags & TSN2_HC_INTEG), 0) && tsn2_isobj(t) && tsn2_o(t)->hc->kind != TSN2_K_FUNC) return tsn2_arr_generic('c', t, argc, argv);
  TSN2_UNUSED; TsnArr2 *a = tsn2_this_arr(t); if (!a) return TSN2_UNDEF; uint32_t len = a->len;
  uint32_t to = tsn2_relidx(TSN2_ARG(0), len, 0), from = tsn2_relidx(TSN2_ARG(1), len, 0), fin = tsn2_relidx(TSN2_ARG(2), len, len);
  if (fin > from && to < len) {
    uint32_t cnt = fin - from; if (cnt > len - to) cnt = len - to;
    memmove(tsn2_arr_els_v(a) + to, tsn2_arr_els_v(a) + from, sizeof(TsnV) * cnt);
    tsn2_wb_range(tsn2_arr_els_v(a) + to, cnt);
  }
  return t;
}
TSN2_FN TsnV tsn2_arr_copy_dense(TsnArr2 *a) {   // holes read as undefined (the change-array-by-copy methods); a: NULL after a throw
  if (!a) return TSN2_UNDEF;
  TsnV r = tsn2_new_arr(a->len, tsn2_arr_els_v(a));
  TsnArr2 *ra = tsn2_arr(r);
  for (uint32_t i = 0; i < ra->len; i++) if (tsn2_arr_get(ra, i) == TSN2_HOLE) tsn2_arr_put(ra, i, TSN2_UNDEF);
  return r;
}
TSN2_NATIVE(tsn2_arr_toreversed) {
  TSN2_UNUSED; TsnV r = tsn2_arr_copy_dense(tsn2_this_arr_ro(t)); if (r == TSN2_UNDEF) return r;
  return tsn2_arr_reverse(self_, r, 0, NULL);
}
TSN2_NATIVE(tsn2_arr_tosorted) {
  TSN2_UNUSED; TsnV cmp = TSN2_ARG(0);
  if (cmp != TSN2_UNDEF && !tsn2_iscallable(cmp)) { tsn2_throw_type_r("%s", "The comparison function must be either a function or undefined"); return TSN2_UNDEF; }
  TsnV r = tsn2_arr_copy_dense(tsn2_this_arr_ro(t)); if (r == TSN2_UNDEF) return r;
  return tsn2_arr_sort(self_, r, argc, argv);
}
TSN2_NATIVE(tsn2_arr_tospliced) {
  TSN2_UNUSED; TsnV r = tsn2_arr_copy_dense(tsn2_this_arr_ro(t)); if (r == TSN2_UNDEF) return r;
  tsn2_arr_splice(self_, r, argc, argv);
  return r;
}
TSN2_NATIVE(tsn2_arr_with) {
  TSN2_UNUSED; TsnArr2 *a = tsn2_this_arr_ro(t); if (!a) return TSN2_UNDEF;
  double d = tsn2_toint_d(tsn2_tonum(TSN2_ARG(0))); if (d < 0) d += a->len;
  if (d < 0 || d >= a->len) {   // V8's message: the index as given (after ToIntegerOrInfinity)
    char m[80], nb[40]; nb[tsn2_numfmt(tsn2_toint_d(tsn2_tonum(TSN2_ARG(0))), nb)] = 0; snprintf(m, sizeof m, "Invalid index : %s", nb);
    tsn2_throw_range(m); return TSN2_UNDEF;
  }
  TsnV r = tsn2_arr_copy_dense(a);
  tsn2_arr_put(tsn2_arr(r), (uint32_t)d, TSN2_ARG(1));
  return r;
}
// keys / values / entries: Array Iterator objects share the Map / Set iterator kind (tsn2_coll.h), with kind 4 / 5 / 6 and
// the array in `c` (an array iterator reads the length at every step, so it sees pushes and truncation)
TSN2_VAR TsnObj2 *tsn2_arriter_proto; TSN2_VAR TsnHC2 *tsn2_arriter_root;
TSN2_FN TsnV tsn2_arr_iter(TsnV t, int kind) {
  // (any other object: the generic steps, a length and elements read from it at every step. A Proxy of an array: mobx,
  // valtio and vue track what a computation read through the handler)
  if (!tsn2_isobj(t) && !tsn2_this_arr(t)) return TSN2_UNDEF;
  // a heap object of the traced iterator kind (tsn2_colliter_trace): the array stays alive and is updated when it moves
  TsnCollIter2 *it = (TsnCollIter2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof(TsnCollIter2));
  it->hc = tsn2_arriter_root; it->s0 = TSN2_UNDEF; it->c = (TsnColl2 *)tsn2_o(t); it->pos = 0; it->kind = 4 + kind;
  return tsn2_ov((TsnObj2 *)it);
}
TSN2_NATIVE(tsn2_arr_keys) { TSN2_UNUSED; return tsn2_arr_iter(t, 0); }
TSN2_NATIVE(tsn2_arr_values) { TSN2_UNUSED; return tsn2_arr_iter(t, 1); }
TSN2_NATIVE(tsn2_arr_entries) { TSN2_UNUSED; return tsn2_arr_iter(t, 2); }
// one step of an array iterator (tsn2_colliter_step / next dispatch here for kinds 4..6)
TSN2_FN bool tsn2_arriter_step(TsnCollIter2 *it, TsnV *out) {
  TsnArr2 *a = (TsnArr2 *)it->c;
  if (a && __builtin_expect(a->hc->kind != TSN2_K_ARRAY, 0)) {
    TsnV ov = tsn2_ov((TsnObj2 *)a);
    double len = tsn2_toint_d(tsn2_tonum(tsn2_getk(ov, tsn2_k_length)));
    if (tsn2_pend) return false;
    if (!(it->pos < len)) { it->c = NULL; return false; }
    uint32_t i = it->pos++;
    TsnV x = it->kind == 4 ? TSN2_UNDEF : tsn2_get_elem(ov, tsn2_num(i));
    if (tsn2_pend) return false;
    *out = it->kind == 4 ? tsn2_num(i) : it->kind == 5 ? x : tsn2_new_arr(2, (TsnV[]){ tsn2_num(i), x });
    return true;
  }
  if (!a || it->pos >= a->len) { it->c = NULL; return false; }
  uint32_t i = it->pos++;
  TsnV x = tsn2_arr_get(a, i) == TSN2_HOLE ? tsn2_get_elem(tsn2_ov((TsnObj2 *)a), tsn2_num(i)) : tsn2_arr_get(a, i);
  *out = it->kind == 4 ? tsn2_num(i) : it->kind == 5 ? x : tsn2_new_arr(2, (TsnV[]){ tsn2_num(i), x });
  return true;
}

// ---- BigInt ----
TSN2_FN TsnBig2 *tsn2_this_big(TsnV t, const char *m) {
  if (tsn2_is_primw(t) && tsn2_isbig(tsn2_primw_unwrap(t))) t = tsn2_primw_unwrap(t);
  if (!tsn2_isbig(t)) { tsn2_throw_type_r("%s requires that 'this' be a BigInt", m); return NULL; }
  return tsn2_b(t);
}
TSN2_NATIVE(tsn2_bigint_call) {
  TSN2_UNUSED; TsnV v = tsn2_toprim(TSN2_ARG(0), 1);
  if (tsn2_pend) return TSN2_UNDEF;
  TSN2_BIGSTAT('B', v, v);
  if (tsn2_isnum(v)) {
    double d = tsn2_d(v);
    if (d != d || isinf(d) || trunc(d) != d) {
      char m[160]; snprintf(m, sizeof m, "The number %s cannot be converted to a BigInt because it is not an integer", tsn2_str_cstr(tsn2_tostr_s(v)));
      tsn2_throw_range(m); return TSN2_UNDEF;
    }
    if (fabs(d) < 18446744073709551616.0) { uint64_t m = (uint64_t)fabs(d); return tsn2_big_new_w((const TsnBigW2 *)&m, 1, d < 0); }   // (one word: no scratch number)
    return tsn2_big_fin(tsn2_bs_from_double(d));
  }
  if (tsn2_isbig(v)) return v;
  if (v == TSN2_TRUE || v == TSN2_FALSE) return tsn2_big_fin(tsn2_bs_small(v == TSN2_TRUE));
  if (tsn2_isstr(v)) {
    TsnBig2 *b;
    if (!tsn2_str_to_big(tsn2_s(v), &b)) {
      char *s = tsn2_str_cstr(tsn2_s(v)); size_t n = strlen(s) + 40; char *m = (char *)malloc(n);
      snprintf(m, n, "Cannot convert %s to a BigInt", s); tsn2_raise(TSN2_E_SYNTAX, m); free(m); free(s);
      return TSN2_UNDEF;
    }
    return tsn2_big_fin(b);
  }
  if (tsn2_issym(v)) { tsn2_throw_type_r("%s", "Cannot convert a Symbol value to a bigint"); return TSN2_UNDEF; }
  tsn2_throw_type_r("Cannot convert %s to a BigInt", v == TSN2_NULL ? "null" : "undefined");
  return TSN2_UNDEF;
}
TSN2_FN TsnV tsn2_bigint_ctor(struct TsnFn2 *self_, int argc, const TsnV *argv, TsnV nt) {
  (void)self_; (void)argc; (void)argv; (void)nt; tsn2_throw_type_r("%s", "BigInt is not a constructor"); return TSN2_UNDEF;
}
TSN2_NATIVE(tsn2_bigintp_tostring) {
  TSN2_UNUSED; TsnBig2 *b = tsn2_this_big(t, "BigInt.prototype.toString"); if (!b) return TSN2_UNDEF;
  double r = TSN2_ARG(0) == TSN2_UNDEF ? 10 : tsn2_toint_d(tsn2_tonum(TSN2_ARG(0)));
  if (r < 2 || r > 36) { tsn2_throw_range("toString() radix argument must be between 2 and 36"); return TSN2_UNDEF; }
  if (r == 10) return tsn2_big_tostr(b);
  uint32_t radix = (uint32_t)r;
  if (!b->n) return tsn2_cs("0");
  uint32_t tn = b->n, *tl = (uint32_t *)malloc(sizeof(uint32_t) * tn); memcpy(tl, b->l, sizeof(uint32_t) * tn);
  size_t cap = (size_t)tn * 32 + 2, k = cap; char *buf = (char *)malloc(cap);
  while (tn) {
    uint32_t d = tsn2_mag_divsmall(tl, tn, radix);
    while (tn && !tl[tn - 1]) tn--;
    buf[--k] = "0123456789abcdefghijklmnopqrstuvwxyz"[d];
  }
  if (b->neg) buf[--k] = '-';
  TsnV s = tsn2_str_lit(buf + k, cap - k);
  free(tl); free(buf);
  return s;
}
TSN2_NATIVE(tsn2_bigintp_valueof) { TSN2_UNUSED; return tsn2_this_big(t, "BigInt.prototype.valueOf") ? tsn2_primw_unwrap(t) : TSN2_UNDEF; }
// Object.prototype.isPrototypeOf / propertyIsEnumerable / __defineGetter__ / __defineSetter__ / __lookupGetter__ /
// __lookupSetter__, on top of the built-in Object.getPrototypeOf / getOwnPropertyDescriptor / defineProperty (taken at
// start-up, so Proxies and the other exotic objects behave as there)
TSN2_VAR TsnV tsn2_op_gpo; TSN2_VAR TsnV tsn2_op_gopd; TSN2_VAR TsnV tsn2_op_dp;
TSN2_FN bool tsn2_op_this(TsnV t) {
  if (!tsn2_nullish(t)) return true;
  tsn2_throw_type_r("%s", "Cannot convert undefined or null to object");
  return false;
}
TSN2_NATIVE(tsn2_objp_isprototypeof) {
  TSN2_UNUSED; TsnV v = TSN2_ARG(0);
  if (!tsn2_isobj(v)) return TSN2_FALSE;
  if (!tsn2_op_this(t)) return TSN2_UNDEF;
  for (;;) {
    v = tsn2_call(tsn2_op_gpo, TSN2_UNDEF, 1, &v); if (tsn2_pend) return TSN2_UNDEF;
    if (v == TSN2_NULL) return TSN2_FALSE;
    if (v == t) return TSN2_TRUE;
  }
}
TSN2_NATIVE(tsn2_objp_propisenum) {
  TSN2_UNUSED; TsnV a[2] = { t, TSN2_ARG(0) };
  if (!tsn2_op_this(t)) return TSN2_UNDEF;
  if (!tsn2_isobj(t)) {   // a primitive's own properties: a string's indices (enumerable) and length (not)
    if (!tsn2_isstr(t) || tsn2_issym(TSN2_ARG(0))) return TSN2_FALSE;
    int64_t i = tsn2_index_key(tsn2_key(TSN2_ARG(0))); if (tsn2_pend) return TSN2_UNDEF;
    return tsn2_bool(i >= 0 && i < (int64_t)tsn2_s(t)->len);
  }
  TsnV d = tsn2_call(tsn2_op_gopd, TSN2_UNDEF, 2, a); if (tsn2_pend || d == TSN2_UNDEF) return tsn2_pend ? TSN2_UNDEF : TSN2_FALSE;
  return tsn2_bool(tsn2_truthy(tsn2_getc(d, "enumerable")));
}
TSN2_FN TsnV tsn2_objp_define_acc(TsnV t, int argc, const TsnV *argv, const char *which) {
  if (!tsn2_op_this(t)) return TSN2_UNDEF;
  TsnV f = TSN2_ARG(1);
  if (!tsn2_iscallable(f)) { tsn2_throw_type_r("Object.prototype.__define%s__: Expecting function", which[0] == 'g' ? "Getter" : "Setter"); return TSN2_UNDEF; }
  TsnV d = tsn2_ov(tsn2_new_plain(4));
  tsn2_setk(d, tsn2_iname(which), f); tsn2_setk(d, tsn2_iname("enumerable"), TSN2_TRUE); tsn2_setk(d, tsn2_iname("configurable"), TSN2_TRUE);
  TsnV a[3] = { t, TSN2_ARG(0), d };
  tsn2_call(tsn2_op_dp, TSN2_UNDEF, 3, a);
  return TSN2_UNDEF;
}
TSN2_NATIVE(tsn2_objp_definegetter) { TSN2_UNUSED; return tsn2_objp_define_acc(t, argc, argv, "get"); }
TSN2_NATIVE(tsn2_objp_definesetter) { TSN2_UNUSED; return tsn2_objp_define_acc(t, argc, argv, "set"); }
TSN2_FN TsnV tsn2_objp_lookup_acc(TsnV t, TsnV key, const char *which) {
  if (!tsn2_op_this(t)) return TSN2_UNDEF;
  TsnV o = t;
  for (;;) {
    TsnV a[2] = { o, key };
    TsnV d = tsn2_call(tsn2_op_gopd, TSN2_UNDEF, 2, a); if (tsn2_pend) return TSN2_UNDEF;
    if (d != TSN2_UNDEF) return tsn2_getc(d, which);   // a data property: undefined
    o = tsn2_call(tsn2_op_gpo, TSN2_UNDEF, 1, &o); if (tsn2_pend) return TSN2_UNDEF;
    if (o == TSN2_NULL) return TSN2_UNDEF;
  }
}
TSN2_NATIVE(tsn2_objp_lookupgetter) { TSN2_UNUSED; return tsn2_objp_lookup_acc(t, TSN2_ARG(0), "get"); }
TSN2_NATIVE(tsn2_objp_lookupsetter) { TSN2_UNUSED; return tsn2_objp_lookup_acc(t, TSN2_ARG(0), "set"); }
// Number.prototype.toLocaleString() in Node's default locale (en-US, ICU's decimal format, no ICU here): the shortest
// decimal spelling rounded half away from zero to at most 3 fraction digits, "," between groups of three, "∞" / "NaN", the
// sign kept on zero ("-0"). Other locales and any options are refused (they need Intl.NumberFormat).
TSN2_NATIVE(tsn2_nump_tolocale) {
  TSN2_UNUSED;
  double d = tsn2_this_num(t, "toLocaleString"); if (tsn2_pend) return TSN2_UNDEF;
  if (!tsn2_coll_locale_ok(TSN2_ARG(0)) || TSN2_ARG(1) != TSN2_UNDEF) { tsn2_unsup("Number.prototype.toLocaleString with locales other than English or with options (Intl.NumberFormat)"); return TSN2_UNDEF; }
  if (d != d) return tsn2_cs("NaN");
  bool neg = signbit(d);
  if (isinf(d)) { const char *u = neg ? "-\xE2\x88\x9E" : "\xE2\x88\x9E"; return tsn2_sv(tsn2_str_utf8(u, strlen(u))); }
  // digits D and exponent E with |d| = 0.D x 10^E
  char *sh = tsn2_str_cstr(tsn2_s(tsn2_tostr(tsn2_num(fabs(d)))));
  size_t sl = strlen(sh); char *D = (char *)malloc(sl + 2); size_t n = 0; long E = 0; bool dot = false;
  const char *p = sh;
  for (; *p && *p != 'e'; p++) {
    if (*p == '.') { dot = true; continue; }
    if (!dot) E++;
    D[n++] = *p;
  }
  if (*p == 'e') E += strtol(p + 1, NULL, 10);
  free(sh);
  size_t z = 0; while (z < n && D[z] == '0') z++;   // leading zeros: 0.0005 → D "5", E -3
  memmove(D, D + z, n - z); n -= z; E -= (long)z;
  long k = E + 3;                                   // digits kept (3 fraction digits)
  if (n == 0 || k < 0) n = 0;
  else if ((size_t)k < n) {
    bool up = D[k] >= '5'; n = (size_t)k;
    for (long i = (long)n - 1; up && i >= 0; i--) { if (D[i] == '9') D[i] = '0'; else { D[i]++; up = false; } }
    if (up) { memmove(D + 1, D, n); D[0] = '1'; n++; E++; }
  }
  while (n && D[n - 1] == '0' && (long)n > E) n--;  // trailing fraction zeros
  TsnBuf2 o = {0};
  if (neg) tsn2_bputs(&o, "-");
  if (E <= 0 || n == 0) tsn2_bputs(&o, "0");
  else for (long i = 0; i < E; i++) { if (i && (E - i) % 3 == 0) tsn2_bputs(&o, ","); char c = (size_t)i < n ? D[i] : '0'; tsn2_bput(&o, &c, 1); }
  if (n && (long)n > E) {
    tsn2_bputs(&o, ".");
    for (long i = E; i < (long)n; i++) { char c = i < 0 ? '0' : D[i]; tsn2_bput(&o, &c, 1); }
  }
  free(D);
  TsnV r = tsn2_str_lit(o.p, o.n); free(o.p);
  return r;
}
// Object.prototype.toLocaleString: this.toString(); Array.prototype.toLocaleString: each element's toLocaleString
// (locales / options passed on, as V8 does), "" for null / undefined, joined with ","
TSN2_NATIVE(tsn2_objp_tolocale) {
  TSN2_UNUSED;
  if (tsn2_nullish(t)) { tsn2_throw_type_r("%s", "Object.prototype.toLocaleString called on null or undefined"); return TSN2_UNDEF; }
  TsnIC2 ic = {0}; return tsn2_call_method(t, tsn2_iname("toString"), &ic, 0, NULL);
}
TSN2_NATIVE(tsn2_arrp_tolocale) {
  TSN2_UNUSED;
  if (tsn2_nullish(t)) { tsn2_throw_type_r("%s", "Array.prototype.toLocaleString called on null or undefined"); return TSN2_UNDEF; }
  TsnIC2 lic = {0}; double len = tsn2_toint(tsn2_get(t, tsn2_k_length, &lic)); if (tsn2_pend) return TSN2_UNDEF;
  TsnStr2 *k = tsn2_iname("toLocaleString");
  TsnV r = tsn2_cs("");
  for (double i = 0; i < len; i++) {
    if (i > 0) r = tsn2_sv(tsn2_str_cat(tsn2_s(r), tsn2_iname(",")));
    TsnV e = tsn2_get_elem(t, tsn2_num(i)); if (tsn2_pend) return TSN2_UNDEF;
    if (tsn2_nullish(e)) continue;
    TsnIC2 ic = {0}; TsnV s = tsn2_call_method(e, k, &ic, argc < 2 ? argc : 2, argv); if (tsn2_pend) return TSN2_UNDEF;
    TsnStr2 *ss = tsn2_tostr_s(s); if (tsn2_pend) return TSN2_UNDEF;
    r = tsn2_sv(tsn2_str_cat(tsn2_s(r), ss));
  }
  return r;
}
TSN2_NATIVE(tsn2_bigintp_tolocale) {
  TSN2_UNUSED; TsnBig2 *b = tsn2_this_big(t, "BigInt.prototype.toLocaleString"); if (!b) return TSN2_UNDEF;
  if (argc > 0 && argv[0] != TSN2_UNDEF) return tsn2_unsup("BigInt.prototype.toLocaleString with locales or options");
  size_t n; char *d = tsn2_big_dec(b, &n);   // (not NUL-terminated) en-US: groups of three
  TsnBuf2 o = {0}; size_t st = d[0] == '-';
  if (st) tsn2_bputs(&o, "-");
  for (size_t i = st; i < n; i++) { if (i > st && (n - i) % 3 == 0) tsn2_bputs(&o, ","); tsn2_bput(&o, d + i, 1); }
  TsnV s = tsn2_str_lit(o.p, o.n); free(o.p); free(d);
  return s;
}
// BigInt.asIntN / asUintN
TSN2_FN TsnV tsn2_bigint_asn(int argc, const TsnV *argv, bool sgn) {
  double bits = tsn2_toint_d(tsn2_tonum(TSN2_ARG(0)));
  if (bits < 0 || bits > 9007199254740991.0) { tsn2_throw_range("Invalid value: not (convertible to) a safe integer"); return TSN2_UNDEF; }
  TsnV v = TSN2_ARG(1);
  if (!tsn2_isbig(v)) {   // ToBigInt: a string is parsed, a boolean is 0n / 1n; a number is a TypeError (unlike BigInt(v))
    if (tsn2_isobj(v)) { v = tsn2_toprim(v, 1); if (tsn2_pend) return TSN2_UNDEF; }
    if (tsn2_isnum(v)) { char *c = tsn2_str_cstr(tsn2_tostr_s(v)); tsn2_throw_type_r("Cannot convert %s to a BigInt", c); free(c); return TSN2_UNDEF; }
    v = tsn2_bigint_call(NULL, TSN2_UNDEF, 1, &v); if (tsn2_pend) return TSN2_UNDEF;
  }
  TSN2_BIGSTAT('U', v, v);
  if (bits > 1 << 20) return tsn2_unsup("BigInt.asIntN / asUintN with more than 2^20 bits");
  uint32_t nb = (uint32_t)bits, n = (nb + 31) / 32 + 1;
  if (!nb) return tsn2_big_fin(tsn2_bs_small(0));
  if (!tsn2_b(v)->neg) {   // a value that is not negative: its low nb bits; the value itself when it has no more (and, signed, bit nb - 1 clear)
    const TsnBig2 *x = tsn2_b(v);
    uint32_t xw = (x->n + 1) >> 1, kw = (nb + 63) >> 6, kb = nb & 63;
    const TsnBigW2 *xp = tsn2_bwp(x);
    if (!x->n) return v;
    uint64_t top = xw >= kw ? xp[kw - 1] & (kb ? ((uint64_t)1 << kb) - 1 : ~(uint64_t)0) : 0;   // word kw - 1 of the result
    bool sbit = sgn && xw >= kw && ((top >> ((nb - 1) & 63)) & 1);
    if (!sbit) {
      if (xw < kw || (xw == kw && top == xp[kw - 1])) return v;
      if (kw <= TSN2_BIGSW) {
        uint64_t r[TSN2_BIGSW];
        for (uint32_t i = 0; i + 1 < kw; i++) r[i] = xp[i];
        r[kw - 1] = top;
        return tsn2_big_new_w((const TsnBigW2 *)r, kw, 0);
      }
    }
  }
  uint32_t *tc = (uint32_t *)calloc(n, sizeof(uint32_t));
  tsn2_big_tc(tsn2_b(v), tc, n);   // two's complement, n limbs
  uint32_t w = nb / 32, r = nb % 32;
  for (uint32_t i = w + (r ? 1 : 0); i < n; i++) tc[i] = 0;
  if (r) tc[w] &= (1u << r) - 1;
  bool neg = sgn && ((tc[(nb - 1) / 32] >> ((nb - 1) % 32)) & 1);
  if (neg) {   // sign-extend from bit nb-1
    if (r) tc[w] |= ~((1u << r) - 1);
    for (uint32_t i = w + (r ? 1 : 0); i < n; i++) tc[i] = 0xFFFFFFFFu;
  }
  TsnBig2 *res;
  if (neg) res = tsn2_bs_from_tc(tc, n);
  else { res = tsn2_big_alloc(n); memcpy(res->l, tc, sizeof(uint32_t) * n); res = tsn2_big_norm(res); }
  free(tc);
  return tsn2_big_fin(res);
}
TSN2_NATIVE(tsn2_bigint_asintn) { TSN2_UNUSED; return tsn2_bigint_asn(argc, argv, true); }
TSN2_NATIVE(tsn2_bigint_asuintn) { TSN2_UNUSED; return tsn2_bigint_asn(argc, argv, false); }

// ---- String.raw, isWellFormed / toWellFormed ----
TSN2_NATIVE(tsn2_string_raw) {
  TSN2_UNUSED; TsnV cooked = TSN2_ARG(0);
  if (tsn2_nullish(cooked)) { tsn2_throw_type_r("%s", "Cannot convert undefined or null to object"); return TSN2_UNDEF; }
  TsnV raw = tsn2_getc(cooked, "raw");
  if (tsn2_nullish(raw)) { tsn2_throw_type_r("%s", "Cannot convert undefined or null to object"); return TSN2_UNDEF; }
  double len = tsn2_toint_d(tsn2_tonum(tsn2_getk(raw, tsn2_k_length)));
  TsnSB2 b = {0};
  for (double i = 0; i < len; i++) {
    tsn2_sb_str(&b, tsn2_tostr_s(tsn2_get_elem(raw, tsn2_num(i))));
    if (i + 1 < len && (int)i + 1 < argc) tsn2_sb_str(&b, tsn2_tostr_s(argv[(int)i + 1]));
  }
  return tsn2_sv(tsn2_sb_done(&b));
}
TSN2_FN TsnStr2 *tsn2_this_str_m(TsnV t, const char *m) {
  if (tsn2_nullish(t)) { tsn2_throw_type_r("String.prototype.%s called on null or undefined", m); return NULL; }
  return tsn2_flat(tsn2_tostr_s(t));
}
TSN2_FN int64_t tsn2_lone_surrogate(TsnStr2 *s) {
  if (s->kind == TSN2_S1) return -1;
  for (uint32_t i = 0; i < s->len; i++) {
    uint16_t c = tsn2_cu(s, i);
    if (c >= 0xD800 && c <= 0xDBFF) { if (i + 1 < s->len && tsn2_cu(s, i + 1) >= 0xDC00 && tsn2_cu(s, i + 1) <= 0xDFFF) { i++; continue; } return i; }
    if (c >= 0xDC00 && c <= 0xDFFF) return i;
  }
  return -1;
}
TSN2_NATIVE(tsn2_strp_iswellformed) { TSN2_UNUSED; TsnStr2 *s = tsn2_this_str_m(t, "isWellFormed"); if (!s) return TSN2_UNDEF; return tsn2_bool(tsn2_lone_surrogate(s) < 0); }
TSN2_NATIVE(tsn2_strp_towellformed) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_str_m(t, "toWellFormed"); if (!s) return TSN2_UNDEF;
  if (tsn2_lone_surrogate(s) < 0) return tsn2_sv(s);
  TsnSB2 b = {0};
  for (uint32_t i = 0; i < s->len; i++) {
    uint16_t c = tsn2_cu(s, i);
    if (c >= 0xD800 && c <= 0xDBFF && i + 1 < s->len && tsn2_cu(s, i + 1) >= 0xDC00 && tsn2_cu(s, i + 1) <= 0xDFFF) { tsn2_sb_unit(&b, c); tsn2_sb_unit(&b, tsn2_cu(s, ++i)); continue; }
    tsn2_sb_unit(&b, c >= 0xD800 && c <= 0xDFFF ? 0xFFFD : c);
  }
  return tsn2_sv(tsn2_sb_done(&b));
}

// ---- Number.prototype.toExponential (exact decimal expansion, round half up like V8's DoubleToExponentialCString) ----
TSN2_NATIVE(tsn2_numproto_toexp) {
  TSN2_UNUSED; double x = tsn2_this_num(t, "Number.prototype.toExponential"); if (tsn2_pend) return TSN2_UNDEF;
  TsnV fa = TSN2_ARG(0);
  double f = tsn2_toint_d(tsn2_tonum(fa));
  if (x != x || isinf(x)) return tsn2_tostr(tsn2_num(x));
  if (f < 0 || f > 100) { tsn2_throw_range("toExponential() argument must be between 0 and 100"); return TSN2_UNDEF; }
  TsnBuf2 b = {0};
  if (x < 0) { tsn2_bputs(&b, "-"); x = -x; }
  char *digits; int e; int p;
  if (fa == TSN2_UNDEF) {
    // as many digits as the shortest round-trip representation
    char nb[40]; size_t nn = tsn2_numfmt(x, nb); nb[nn] = 0;
    char dg[40]; int nd = 0, dot = -1, ex = 0; bool lead = true; int lz = 0;
    for (size_t i = 0; i < nn; i++) {
      char c = nb[i];
      if (c == '.') { dot = nd + lz; continue; }
      if (c == 'e') { ex = atoi(nb + i + 1); break; }
      if (lead && c == '0') { lz++; continue; }
      lead = false; dg[nd++] = c;
    }
    if (dot < 0) dot = nd + lz;
    while (nd > 1 && dg[nd - 1] == '0') nd--;
    if (!nd) { dg[0] = '0'; nd = 1; e = 0; } else e = dot - lz - 1 + ex;
    p = nd; digits = (char *)malloc((size_t)p + 1); memcpy(digits, dg, (size_t)p); digits[p] = 0;
  } else {
    p = (int)f + 1;
    if (x == 0) { digits = (char *)malloc((size_t)p + 1); memset(digits, '0', (size_t)p); digits[p] = 0; e = 0; }
    else {
      size_t il; char *ex = tsn2_exact_dec(x, &il);
      size_t nd = strlen(ex) - 1; char *dg = (char *)malloc(nd + 1); memcpy(dg, ex, il); memcpy(dg + il, ex + il + 1, nd - il); dg[nd] = 0;
      size_t lead = 0; while (lead < nd && dg[lead] == '0') lead++;
      e = (int)il - (int)lead - 1;
      bool carry; char *r = tsn2_round_digits(dg + lead, nd - lead, (size_t)p, &carry);
      digits = (char *)malloc((size_t)p + 1);
      if (carry) { memcpy(digits, r, (size_t)p); e++; } else memcpy(digits, r + 1, (size_t)p);
      digits[p] = 0; free(r); free(dg); free(ex);
    }
  }
  tsn2_bput(&b, digits, 1);
  if (p > 1) { tsn2_bputs(&b, "."); tsn2_bput(&b, digits + 1, (size_t)p - 1); }
  char eb[16]; snprintf(eb, sizeof eb, "e%c%d", e >= 0 ? '+' : '-', abs(e)); tsn2_bputs(&b, eb);
  TsnStr2 *s = tsn2_str1(b.p, b.n); free(b.p); free(digits);
  return tsn2_sv(s);
}

// Error.captureStackTrace: rt/tsn2_exc.h (w-v2exc; frames refused at the read of `stack`, not at the capture)

// ---- encodeURI / encodeURIComponent / decodeURI / decodeURIComponent / escape / unescape (ECMA-262 19.2.6, B.2.1) ----
TSN2_FN bool tsn2_uri_in(uint16_t c, const char *set) { return c < 128 && c && strchr(set, (int)c) != NULL; }
#define TSN2_URI_ALNUM "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"
TSN2_FNS TsnV tsn2_uri_encode(TsnV v, const char *extra) {
  TsnStr2 *s = tsn2_flat(tsn2_tostr_s(v));
  TsnSB2 b = {0};
  static const char hex[] = "0123456789ABCDEF";
  for (uint32_t i = 0; i < s->len; i++) {
    uint16_t c = tsn2_cu(s, i);
    if (tsn2_uri_in(c, TSN2_URI_ALNUM "-_.!~*'()") || tsn2_uri_in(c, extra)) { tsn2_sb_unit(&b, c); continue; }
    uint32_t cp = c;
    if (c >= 0xDC00 && c <= 0xDFFF) { free(b.u); tsn2_raise(TSN2_E_URI, "URI malformed"); return TSN2_UNDEF; }
    if (c >= 0xD800 && c <= 0xDBFF) {
      if (i + 1 >= s->len || tsn2_cu(s, i + 1) < 0xDC00 || tsn2_cu(s, i + 1) > 0xDFFF) { free(b.u); tsn2_raise(TSN2_E_URI, "URI malformed"); return TSN2_UNDEF; }
      cp = 0x10000 + ((uint32_t)(c - 0xD800) << 10) + (tsn2_cu(s, ++i) - 0xDC00);
    }
    uint8_t u[4]; int n;
    if (cp < 0x80) { u[0] = (uint8_t)cp; n = 1; }
    else if (cp < 0x800) { u[0] = (uint8_t)(0xC0 | cp >> 6); u[1] = (uint8_t)(0x80 | (cp & 63)); n = 2; }
    else if (cp < 0x10000) { u[0] = (uint8_t)(0xE0 | cp >> 12); u[1] = (uint8_t)(0x80 | ((cp >> 6) & 63)); u[2] = (uint8_t)(0x80 | (cp & 63)); n = 3; }
    else { u[0] = (uint8_t)(0xF0 | cp >> 18); u[1] = (uint8_t)(0x80 | ((cp >> 12) & 63)); u[2] = (uint8_t)(0x80 | ((cp >> 6) & 63)); u[3] = (uint8_t)(0x80 | (cp & 63)); n = 4; }
    for (int q = 0; q < n; q++) { tsn2_sb_unit(&b, '%'); tsn2_sb_unit(&b, (uint16_t)hex[u[q] >> 4]); tsn2_sb_unit(&b, (uint16_t)hex[u[q] & 15]); }
  }
  return tsn2_sv(tsn2_sb_done(&b));
}
TSN2_FN int tsn2_uri_hexv(uint16_t c) { return c >= '0' && c <= '9' ? c - '0' : (c | 32) >= 'a' && (c | 32) <= 'f' ? (c | 32) - 'a' + 10 : -1; }
TSN2_FN int tsn2_uri_byte(TsnStr2 *s, uint32_t k) {   // the byte of "%XY" at k, or -1
  if (k + 2 >= s->len + 0u || tsn2_cu(s, k) != '%') return -1;
  int h = tsn2_uri_hexv(tsn2_cu(s, k + 1)), l = tsn2_uri_hexv(tsn2_cu(s, k + 2));
  return h < 0 || l < 0 ? -1 : h * 16 + l;
}
TSN2_FN TsnV tsn2_uri_decode(TsnV v, const char *reserved) {
  TsnStr2 *s = tsn2_flat(tsn2_tostr_s(v));
  TsnSB2 b = {0};
  for (uint32_t k = 0; k < s->len; k++) {
    uint16_t c = tsn2_cu(s, k);
    if (c != '%') { tsn2_sb_unit(&b, c); continue; }
    uint32_t start = k;
    if (k + 2 >= s->len) goto bad;
    int byte = tsn2_uri_byte(s, k);
    if (byte < 0) goto bad;
    k += 2;
    if (byte < 0x80) {
      if (tsn2_uri_in((uint16_t)byte, reserved)) { for (uint32_t q = start; q <= k; q++) tsn2_sb_unit(&b, tsn2_cu(s, q)); }
      else tsn2_sb_unit(&b, (uint16_t)byte);
      continue;
    }
    int n = (byte & 0xE0) == 0xC0 ? 2 : (byte & 0xF0) == 0xE0 ? 3 : (byte & 0xF8) == 0xF0 ? 4 : 0;
    if (!n) goto bad;
    uint32_t cp = (uint32_t)byte & (n == 2 ? 0x1F : n == 3 ? 0x0F : 0x07);
    for (int j = 1; j < n; j++) {
      k++;
      int bb = tsn2_uri_byte(s, k);
      if (bb < 0 || (bb & 0xC0) != 0x80) goto bad;
      k += 2;
      cp = cp << 6 | ((uint32_t)bb & 0x3F);
    }
    if ((n == 2 && cp < 0x80) || (n == 3 && cp < 0x800) || (n == 4 && (cp < 0x10000 || cp > 0x10FFFF)) || (cp >= 0xD800 && cp <= 0xDFFF)) goto bad;
    if (cp < 0x10000) tsn2_sb_unit(&b, (uint16_t)cp);
    else { cp -= 0x10000; tsn2_sb_unit(&b, (uint16_t)(0xD800 + (cp >> 10))); tsn2_sb_unit(&b, (uint16_t)(0xDC00 + (cp & 0x3FF))); }
  }
  return tsn2_sv(tsn2_sb_done(&b));
bad:
  free(b.u); tsn2_raise(TSN2_E_URI, "URI malformed");
  return TSN2_UNDEF;
}
TSN2_NATIVE(tsn2_g_encodeuri) { TSN2_UNUSED; return tsn2_uri_encode(TSN2_ARG(0), ";/?:@&=+$,#"); }
TSN2_NATIVE(tsn2_g_encodeuric) { TSN2_UNUSED; return tsn2_uri_encode(TSN2_ARG(0), ""); }
TSN2_NATIVE(tsn2_g_decodeuri) { TSN2_UNUSED; return tsn2_uri_decode(TSN2_ARG(0), ";/?:@&=+$,#"); }
TSN2_NATIVE(tsn2_g_decodeuric) { TSN2_UNUSED; return tsn2_uri_decode(TSN2_ARG(0), ""); }
TSN2_NATIVE(tsn2_g_escape) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_flat(tsn2_tostr_s(TSN2_ARG(0))); TsnSB2 b = {0};
  static const char hex[] = "0123456789ABCDEF";
  for (uint32_t i = 0; i < s->len; i++) {
    uint16_t c = tsn2_cu(s, i);
    if (tsn2_uri_in(c, TSN2_URI_ALNUM "@*_+-./")) tsn2_sb_unit(&b, c);
    else if (c < 256) { tsn2_sb_unit(&b, '%'); tsn2_sb_unit(&b, (uint16_t)hex[c >> 4]); tsn2_sb_unit(&b, (uint16_t)hex[c & 15]); }
    else { tsn2_sb_cs(&b, "%u"); for (int q = 12; q >= 0; q -= 4) tsn2_sb_unit(&b, (uint16_t)hex[(c >> q) & 15]); }
  }
  return tsn2_sv(tsn2_sb_done(&b));
}
TSN2_NATIVE(tsn2_g_unescape) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_flat(tsn2_tostr_s(TSN2_ARG(0))); TsnSB2 b = {0};
  for (uint32_t i = 0; i < s->len; i++) {
    uint16_t c = tsn2_cu(s, i);
    if (c == '%' && i + 5 < s->len && tsn2_cu(s, i + 1) == 'u') {
      int h[4], ok = 1; for (int q = 0; q < 4; q++) { h[q] = tsn2_uri_hexv(tsn2_cu(s, i + 2 + q)); if (h[q] < 0) ok = 0; }
      if (ok) { tsn2_sb_unit(&b, (uint16_t)(h[0] << 12 | h[1] << 8 | h[2] << 4 | h[3])); i += 5; continue; }
    }
    if (c == '%' && i + 2 < s->len) {
      int x = tsn2_uri_hexv(tsn2_cu(s, i + 1)), y = tsn2_uri_hexv(tsn2_cu(s, i + 2));
      if (x >= 0 && y >= 0) { tsn2_sb_unit(&b, (uint16_t)(x * 16 + y)); i += 2; continue; }
    }
    tsn2_sb_unit(&b, c);
  }
  return tsn2_sv(tsn2_sb_done(&b));
}

TSN2_NATIVE(tsn2_return_this) { TSN2_UNUSED; return t; }

// ---- String.prototype.normalize: QuickJS's libunicode (linked for RegExp; v1 compared its tables with Node's code point
// by code point for all four forms). Lone surrogates pass through as code points. ----
#ifdef TSN2_HAVE_REGEX
TSN2_FN void *tsn2_nf_realloc(void *opaque, void *ptr, size_t size) { (void)opaque; if (size == 0) { free(ptr); return NULL; } return realloc(ptr, size); }
TSN2_NATIVE(tsn2_strp_normalize) {
  TSN2_UNUSED; TsnStr2 *s = tsn2_this_str(t, "normalize"); if (!s) return TSN2_UNDEF;
  int form = 0;   // UNICODE_NFC
  TsnV fv = TSN2_ARG(0);
  if (fv != TSN2_UNDEF) {
    TsnStr2 *f = tsn2_tostr_s(fv); if (tsn2_pend) return TSN2_UNDEF;
    char *fs = tsn2_str_cstr(f);
    if (!strcmp(fs, "NFC")) form = 0; else if (!strcmp(fs, "NFD")) form = 1; else if (!strcmp(fs, "NFKC")) form = 2; else if (!strcmp(fs, "NFKD")) form = 3;
    else form = -1;
    free(fs);
    if (form < 0) { tsn2_raise(TSN2_E_RANGE, "The normalization form should be one of NFC, NFD, NFKC, NFKD."); return TSN2_UNDEF; }
  }
  uint32_t n = s->len; bool ascii = true;
  for (uint32_t i = 0; i < n && ascii; i++) if (tsn2_cu(s, i) >= 0x80) ascii = false;
  if (ascii) return tsn2_sv(s);   // all four forms of ASCII text are the text itself
  uint32_t *src = (uint32_t *)malloc(sizeof(uint32_t) * (n + 1)), k = 0, *dst = NULL;
  for (uint32_t i = 0; i < n; i++) {
    uint32_t c = tsn2_cu(s, i);
    if (c >= 0xD800 && c <= 0xDBFF && i + 1 < n && tsn2_cu(s, i + 1) >= 0xDC00 && tsn2_cu(s, i + 1) <= 0xDFFF) { c = 0x10000 + ((c - 0xD800) << 10) + (tsn2_cu(s, i + 1) - 0xDC00); i++; }
    src[k++] = c;
  }
  int m = unicode_normalize(&dst, src, (int)k, (UnicodeNormalizationEnum)form, NULL, tsn2_nf_realloc);
  free(src);
  if (m < 0) { tsn2_flush(); fputs("tsn: out of memory\n", stderr); abort(); }
  TsnSB2 b = {0};
  for (int i = 0; i < m; i++) {
    uint32_t c = dst[i];
    if (c >= 0x10000) { c -= 0x10000; tsn2_sb_unit(&b, (uint16_t)(0xD800 + (c >> 10))); tsn2_sb_unit(&b, (uint16_t)(0xDC00 + (c & 0x3FF))); }
    else tsn2_sb_unit(&b, (uint16_t)c);
  }
  free(dst);
  return tsn2_sv(tsn2_sb_done(&b));
}
TSN2_FN void tsn2_normalize_init(void) { (tsn2_defn_over)(tsn2_string_proto, "normalize", tsn2_strp_normalize); }   // (its own group: not in tsn2_mtab.h)
#endif

// ---- FinalizationRegistry: register / unregister with the spec's checks. Cleanup callbacks never run: the spec allows
// that (an implementation need not ever collect a target), and a Node program cannot rely on when or whether they run;
// unregister tokens are held WEAKLY in a hash set (TsnColl2, st=1) so tokens never leak and unregister() is O(1). ----
#define TSN2_K_FINREG 0x50
typedef struct { TsnHC2 *hc; TsnV s0; TsnV cleanup; TsnColl2 *tokens; } TsnFinReg2;
TSN2_VAR TsnObj2 *tsn2_finreg_proto;
TSN2_FN void tsn2_finreg_trace(void *p) {
  TsnFinReg2 *r = (TsnFinReg2 *)p;
  tsn2_visit_inline((TsnObj2 *)r, 1); tsn2_visit_v(&r->cleanup); tsn2_visit_p((void **)(void *)&r->tokens);
}
TSN2_GC_KIND(TSN2_K_FINREG, tsn2_finreg_trace)
TSN2_NATIVE(tsn2_finreg_call) { TSN2_UNUSED; tsn2_raise(TSN2_E_TYPE, "Constructor FinalizationRegistry requires 'new'"); return TSN2_UNDEF; }
TSN2_FN TsnV tsn2_finreg_ctor(struct TsnFn2 *self_, int argc, const TsnV *argv, TsnV nt) {
  (void)self_; TsnV cb = TSN2_ARG(0);
  if (!tsn2_iscallable(cb)) { tsn2_raise(TSN2_E_TYPE, "FinalizationRegistry: cleanup must be callable"); return TSN2_UNDEF; }
  TsnObj2 *proto = tsn2_proto_from_ctor(nt, tsn2_finreg_proto);
  TsnColl2 *toks = tsn2_coll_new(false, tsn2_weakset_proto);
  toks->hc = tsn2_hc_proot(1, TSN2_K_WEAKSET, tsn2_weakset_proto);
  TsnFinReg2 *r = (TsnFinReg2 *)tsn2_alloc(TSN2_GK_OBJ, sizeof *r);
  r->hc = tsn2_hc_proot(1, TSN2_K_FINREG, proto);
  r->s0 = TSN2_UNDEF; r->cleanup = cb; r->tokens = toks;
  return tsn2_ov((TsnObj2 *)r);
}
TSN2_FN TsnFinReg2 *tsn2_this_finreg(TsnV t, const char *m) {
  if (tsn2_isobj(t) && tsn2_o(t)->hc->kind == TSN2_K_FINREG) return (TsnFinReg2 *)tsn2_o(t);
  char h[96]; snprintf(h, sizeof h, "Method FinalizationRegistry.prototype.%s called on incompatible receiver ", m);
  tsn2_raise_type_v(h, t, "", false);
  return NULL;
}
// CanBeHeldWeakly: objects and symbols that are not registered (Symbol.for)
TSN2_FN bool tsn2_can_be_held_weakly(TsnV v) {
  if (tsn2_isobj(v)) return true;
  if (tsn2_issym(v)) return tsn2_symbol_keyfor(NULL, TSN2_UNDEF, 1, &v) == TSN2_UNDEF;
  return false;
}
TSN2_NATIVE(tsn2_finregp_register) {
  TSN2_UNUSED; TsnFinReg2 *r = tsn2_this_finreg(t, "register"); if (!r) return TSN2_UNDEF;
  TsnV target = TSN2_ARG(0), held = TSN2_ARG(1), tok = TSN2_ARG(2);
  if (!tsn2_can_be_held_weakly(target)) { tsn2_raise(TSN2_E_TYPE, "FinalizationRegistry.prototype.register: invalid target"); return TSN2_UNDEF; }
  if (target == held) { tsn2_raise(TSN2_E_TYPE, "FinalizationRegistry.prototype.register: target and holdings must not be same"); return TSN2_UNDEF; }
  if (tok != TSN2_UNDEF && !tsn2_can_be_held_weakly(tok)) { tsn2_raise_type_v("Invalid unregisterToken ('", tok, "')", false); return TSN2_UNDEF; }
  if (tok != TSN2_UNDEF) tsn2_coll_add(r->tokens, tok, TSN2_UNDEF);
  return TSN2_UNDEF;
}
TSN2_NATIVE(tsn2_finregp_unregister) {
  TSN2_UNUSED; TsnFinReg2 *r = tsn2_this_finreg(t, "unregister"); if (!r) return TSN2_UNDEF;
  TsnV tok = TSN2_ARG(0);
  if (!tsn2_can_be_held_weakly(tok)) { tsn2_raise_type_v("Invalid unregisterToken ('", tok, "')", false); return TSN2_UNDEF; }
  return tsn2_bool(tsn2_coll_del(r->tokens, tok));
}
TSN2_FN void tsn2_def_tag(TsnObj2 *o, const char *tag) {
  TsnStr2 *k = tsn2_sym(tsn2_getc(tsn2_getc(tsn2_ov(tsn2_global), "Symbol"), "toStringTag"));
  tsn2_def_own(tsn2_ov(o), k, tsn2_cs(tag), TSN2_A_NOENUM | TSN2_A_RO);
}

// Object.groupBy / Map.groupBy (ES2024): the items of an iterable grouped by the callback's key, in first-seen order
TSN2_FN TsnV tsn2_groupby(int argc, const TsnV *argv, bool map) {
  TsnV items = TSN2_ARG(0), cb = TSN2_ARG(1);
  if (tsn2_nullish(items)) { tsn2_throw_type_r("%s is not iterable", items == TSN2_NULL ? "null" : "undefined"); return TSN2_UNDEF; }
  if (!tsn2_need_fn_r(cb)) return TSN2_UNDEF;
  if (!tsn2_isarr(items)) { items = tsn2_get_iterator(items); if (tsn2_pend) return TSN2_UNDEF; items = tsn2_iter_rest(items); if (tsn2_pend) return TSN2_UNDEF; }
  TsnV r = map ? tsn2_ov((TsnObj2 *)tsn2_coll_new(true, tsn2_map_proto)) : tsn2_ov(tsn2_obj_alloc(tsn2_hc_nullroot()));
  for (uint32_t i = 0; i < tsn2_arr(items)->len; i++) {
    TsnV v = tsn2_arr_get(tsn2_arr(items), i); if (v == TSN2_HOLE) v = TSN2_UNDEF;
    TsnV a2[2] = { v, tsn2_num(i) };
    TsnV k = tsn2_call(cb, TSN2_UNDEF, 2, a2); if (tsn2_pend) return TSN2_UNDEF;
    TsnV g;
    if (map) {
      g = tsn2_mapp_get(NULL, r, 1, &k);
      if (g == TSN2_UNDEF) { g = tsn2_new_arr(0, NULL); TsnV kv[2] = { k, g }; tsn2_mapp_set(NULL, r, 2, kv); }
    } else {
      TsnStr2 *ks = tsn2_key(k); if (tsn2_pend) return TSN2_UNDEF;
      int j = tsn2_hc_find(tsn2_o(r)->hc, ks);
      if (j >= 0) g = *tsn2_slot(tsn2_o(r), (uint32_t)j);
      else { g = tsn2_new_arr(0, NULL); tsn2_def_own(r, ks, g, 0); }
    }
    tsn2_arr_push1(g, v);
  }
  return r;
}
TSN2_NATIVE(tsn2_object_groupby) { TSN2_UNUSED; return tsn2_groupby(argc, argv, false); }
TSN2_NATIVE(tsn2_map_groupby) { TSN2_UNUSED; return tsn2_groupby(argc, argv, true); }
TSN2_FN TSN2_RCOLD void tsn2_lib2_init(void) {
  tsn2_dk_value = tsn2_iname("value"); tsn2_dk_writable = tsn2_iname("writable"); tsn2_dk_enumerable = tsn2_iname("enumerable");
  tsn2_dk_configurable = tsn2_iname("configurable"); tsn2_dk_get = tsn2_iname("get"); tsn2_dk_set = tsn2_iname("set");
  TsnObj2 *oc = tsn2_o(tsn2_getc(tsn2_ov(tsn2_global), "Object"));
  tsn2_defn_over(oc, "is", tsn2_object_is);
  tsn2_defn(oc, "groupBy", tsn2_object_groupby);
  if (tsn2_grp_coll) tsn2_defn(tsn2_o(tsn2_getc(tsn2_ov(tsn2_global), "Map")), "groupBy", tsn2_map_groupby);
  tsn2_finreg_proto = tsn2_new_plain(4);
  tsn2_defn_over(tsn2_finreg_proto, "register", tsn2_finregp_register);
  tsn2_defn_over(tsn2_finreg_proto, "unregister", tsn2_finregp_unregister);
  tsn2_def_tag(tsn2_finreg_proto, "FinalizationRegistry");
  {
    TsnV fc = tsn2_native_ctor("FinalizationRegistry", tsn2_finreg_call, tsn2_finreg_ctor);
    tsn2_defv(tsn2_o(fc), "prototype", tsn2_ov(tsn2_finreg_proto), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
    tsn2_defv(tsn2_finreg_proto, "constructor", fc, TSN2_A_NOENUM);
    tsn2_defv(tsn2_global, "FinalizationRegistry", fc, TSN2_A_NOENUM);
  }
  tsn2_def_tag(tsn2_weakref_proto, "WeakRef");
  tsn2_def_tag(tsn2_symbol_proto, "Symbol");
  // Symbol.prototype[@@toPrimitive] (read-only, configurable; core-js tests for it and patches the built-in when it is missing)
  tsn2_def_own(tsn2_ov(tsn2_symbol_proto), tsn2_sym(tsn2_getc(tsn2_getc(tsn2_ov(tsn2_global), "Symbol"), "toPrimitive")),
               tsn2_closure(tsn2_symp_valueof, "[Symbol.toPrimitive]", 0, NULL), TSN2_A_NOENUM | TSN2_A_RO);
  // the other built-ins' @@toStringTag (V8: a read-only data property; Map / Set before their @@iterator, below)
  tsn2_def_tag(tsn2_map_proto, "Map"); tsn2_def_tag(tsn2_set_proto, "Set");
  tsn2_def_tag(tsn2_weakmap_proto, "WeakMap"); tsn2_def_tag(tsn2_weakset_proto, "WeakSet");
  tsn2_def_tag(tsn2_colliter_proto, "Map Iterator"); tsn2_def_tag(tsn2_setiter_proto, "Set Iterator");
  tsn2_def_tag(tsn2_reiter_proto, "RegExp String Iterator");
  for (const char *const *n = (const char *const[]){ "JSON", "Math", "Reflect", NULL }; *n; n++) {
    TsnV o = tsn2_getc(tsn2_ov(tsn2_global), *n);
    if (tsn2_isobj(o)) tsn2_def_tag(tsn2_o(o), *n);
  }
  tsn2_defn_over(oc, "create", tsn2_object_create_props);
  tsn2_defn_over(oc, "defineProperty", tsn2_object_defprop);
  tsn2_defn_over(oc, "defineProperties", tsn2_object_defprops);
  tsn2_defn_over(oc, "getOwnPropertyDescriptors", tsn2_object_gopds);
  tsn2_defn_over(oc, "getOwnPropertyNames", tsn2_object_gopn);
  TsnV rf = tsn2_getc(tsn2_ov(tsn2_global), "Reflect");
  if (tsn2_isobj(rf)) tsn2_def_own(rf, tsn2_iname("defineProperty"), tsn2_closure(tsn2_reflect_defprop, "defineProperty", 0, NULL), TSN2_A_NOENUM);

  TsnObj2 *ap = tsn2_array_proto;
  if (tsn2_grp_normalize) tsn2_grp_normalize();
  tsn2_defn_over(ap, "copyWithin", tsn2_arr_copywithin);
  tsn2_defn_over(ap, "toReversed", tsn2_arr_toreversed);
  tsn2_defn_over(ap, "toSorted", tsn2_arr_tosorted);
  tsn2_defn_over(ap, "toSpliced", tsn2_arr_tospliced);
  tsn2_defn_over(ap, "with", tsn2_arr_with);
  tsn2_defn_over(ap, "keys", tsn2_arr_keys);
  tsn2_defn_over(ap, "values", tsn2_arr_values);
  tsn2_defn_over(ap, "entries", tsn2_arr_entries);
  tsn2_arriter_proto = tsn2_new_plain(4); tsn2_mark_builtin(tsn2_arriter_proto);
  tsn2_arriter_root = tsn2_hc_newroot(1, TSN2_K_COLLITER, tsn2_arriter_proto);
  tsn2_defn_over(tsn2_arriter_proto, "next", tsn2_colliter_next);
  tsn2_def_tag(tsn2_arriter_proto, "Array Iterator");

  // @@iterator of the built-in iterables / iterators (for user code that calls it or spreads through the protocol)
  tsn2_def_own(tsn2_ov(ap), tsn2_k_symiter, tsn2_getc(tsn2_ov(ap), "values"), TSN2_A_NOENUM);
  if (tsn2_grp_coll) {
    tsn2_def_own(tsn2_ov(tsn2_map_proto), tsn2_k_symiter, tsn2_getc(tsn2_ov(tsn2_map_proto), "entries"), TSN2_A_NOENUM);
    tsn2_def_own(tsn2_ov(tsn2_set_proto), tsn2_k_symiter, tsn2_getc(tsn2_ov(tsn2_set_proto), "values"), TSN2_A_NOENUM);
  }
  tsn2_def_own(tsn2_ov(tsn2_arriter_proto), tsn2_k_symiter, tsn2_closure(tsn2_return_this, "[Symbol.iterator]", 0, NULL), TSN2_A_NOENUM);
  tsn2_iterator_proto_init(tsn2_arriter_proto);

  tsn2_bigint_proto = tsn2_new_plain(8);
  tsn2_defn_over(tsn2_bigint_proto, "toString", tsn2_bigintp_tostring);
  tsn2_defn_over(tsn2_bigint_proto, "valueOf", tsn2_bigintp_valueof);
  tsn2_defn_over(tsn2_bigint_proto, "toLocaleString", tsn2_bigintp_tolocale);
  tsn2_defn_over(tsn2_number_proto, "toLocaleString", tsn2_nump_tolocale);
  tsn2_defn_over(tsn2_object_proto, "toLocaleString", tsn2_objp_tolocale);
  {
    TsnV oc = tsn2_getc(tsn2_ov(tsn2_global), "Object");
    tsn2_op_gpo = tsn2_getc(oc, "getPrototypeOf"); tsn2_op_gopd = tsn2_getc(oc, "getOwnPropertyDescriptor"); tsn2_op_dp = tsn2_getc(oc, "defineProperty");
    tsn2_defn_over(tsn2_object_proto, "isPrototypeOf", tsn2_objp_isprototypeof);
    tsn2_defn_over(tsn2_object_proto, "propertyIsEnumerable", tsn2_objp_propisenum);
    tsn2_defn_over(tsn2_object_proto, "__defineGetter__", tsn2_objp_definegetter);
    tsn2_defn_over(tsn2_object_proto, "__defineSetter__", tsn2_objp_definesetter);
    tsn2_defn_over(tsn2_object_proto, "__lookupGetter__", tsn2_objp_lookupgetter);
    tsn2_defn_over(tsn2_object_proto, "__lookupSetter__", tsn2_objp_lookupsetter);
  }
  tsn2_defn_over(tsn2_array_proto, "toLocaleString", tsn2_arrp_tolocale);
  TsnV bc = tsn2_native_ctor("BigInt", tsn2_bigint_call, tsn2_bigint_ctor);
  tsn2_defn_over(tsn2_o(bc), "asIntN", tsn2_bigint_asintn);
  tsn2_defn_over(tsn2_o(bc), "asUintN", tsn2_bigint_asuintn);
  tsn2_defv(tsn2_o(bc), "prototype", tsn2_ov(tsn2_bigint_proto), TSN2_A_NOENUM | TSN2_A_RO | TSN2_A_NOCONF);
  tsn2_defv(tsn2_bigint_proto, "constructor", bc, TSN2_A_NOENUM);
  tsn2_def_tag(tsn2_bigint_proto, "BigInt");
  tsn2_defv(tsn2_global, "BigInt", bc, TSN2_A_NOENUM);

  TsnObj2 *sc = tsn2_o(tsn2_getc(tsn2_ov(tsn2_global), "String"));
  tsn2_defn_over(sc, "raw", tsn2_string_raw);
  tsn2_defn_over(tsn2_string_proto, "isWellFormed", tsn2_strp_iswellformed);
  tsn2_defn_over(tsn2_string_proto, "toWellFormed", tsn2_strp_towellformed);
  tsn2_def_own(tsn2_ov(tsn2_number_proto), tsn2_iname("toExponential"), tsn2_closure(tsn2_numproto_toexp, "toExponential", 0, NULL), TSN2_A_NOENUM);
  tsn2_defv(tsn2_global, "global", tsn2_ov(tsn2_global), 0);   // Node's alias of globalThis (enumerable, as in Node)
  tsn2_defn_over(tsn2_global, "encodeURI", tsn2_g_encodeuri);
  tsn2_defn_over(tsn2_global, "encodeURIComponent", tsn2_g_encodeuric);
  tsn2_defn_over(tsn2_global, "decodeURI", tsn2_g_decodeuri);
  tsn2_defn_over(tsn2_global, "decodeURIComponent", tsn2_g_decodeuric);
  tsn2_defn_over(tsn2_global, "escape", tsn2_g_escape);
  tsn2_defn_over(tsn2_global, "unescape", tsn2_g_unescape);
}
#endif

// Intl and the locale-sensitive methods: only in programs whose link set has icu (src/lir_opt.rs link_set)
#ifdef TSN2_ICU
#include "tsn2_icu.h"
#endif
#ifdef TSN2_ICUSEG
#include "tsn2_icuseg.h"
#endif
