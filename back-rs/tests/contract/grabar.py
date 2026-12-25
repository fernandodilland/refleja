#!/usr/bin/env python3
"""Graba lo que contesta el backend Python (back/) para que `tests/contrato.rs` lo compare después sin él.

Usa los mismos casos que diff.py y escribe back-rs/tests/contrato/{desarrollo,produccion,fichas_de_python,arranque}.json.
Todo es inventado (secretos «jjjj…», usuario admin_test, IP de documentación): no toca producción ni lee ningún .env.

Uso:  back-rs/tests/contract/grabar.py   (requiere scripts/mariadb_local.sh start y back/.venv, o PY_REFERENCIA=<python>)
"""
import base64, hashlib, http.client, json, os, re, subprocess, sys, tempfile, time
from datetime import datetime, timezone
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).parent))
import diff as D

SALIDA = D.RS / "tests" / "contrato"
BD = "refleja_grabar"
D.PORT_PY, D.PORT_MOCK = 29852, 29854  # aparte de los de diff.py
D.BASE_ENV["TURNSTILE_VERIFY_URL"] = f"http://127.0.0.1:{D.PORT_MOCK}/siteverify"
if os.environ.get("PY_REFERENCIA"):
    D.PY = Path(os.environ["PY_REFERENCIA"])
# Fechas fijas para que las fichas escritas en el JSON valgan siempre (o estén siempre caducadas).
EMITIDA, CADUCA = 1790000000, 4102444800  # 21 sep 2026 y 1 ene 2100
JTI = "11111111-2222-4333-8444-555555555555"


def pyjwt(secreto, datos):
    """Ficha firmada por PyJWT de verdad, no por este script."""
    datos = {**datos, "iat": EMITIDA, "exp": CADUCA}
    codigo = "import jwt,json,sys; print(jwt.encode(json.loads(sys.argv[1]), sys.argv[2], algorithm='HS256'))"
    return subprocess.run([str(D.PY), "-c", codigo, json.dumps(datos), secreto], check=True, capture_output=True, text=True,
                          cwd=tempfile.gettempdir()).stdout.strip()


def fichas_fijas():
    H, P, J = {"alg": "HS256", "typ": "JWT"}, D.SECRETS["PUBLIC_TOKEN_SECRET"], D.SECRETS["JWT_SECRET"]
    f = lambda s, d, exp=CADUCA, h=H: D.forge(s, h, {**d, "iat": EMITIDA, "exp": exp})
    viva = {"typ": "access", "username": "x"}
    return dict(
        expired_public=f(P, {"typ": "public", "vid": "abc"}, EMITIDA + 10), wrong_typ=f(P, {"typ": "access", "vid": "abc"}),
        alg_none=f("", {"typ": "public", "vid": "abc"}, h={"alg": "none", "typ": "JWT"}).rsplit(".", 1)[0] + ".",
        no_vid=f(P, {"typ": "public"}), expired_access=f(J, {**viva, "sub": "1"}, EMITIDA + 10), sub_int=f(J, {**viva, "sub": 1}),
        inactive_access=f(J, {**viva, "sub": "2"}), ghost_access=f(J, {**viva, "sub": "99999"}),
    )


def hoy():
    return datetime.now(timezone.utc).strftime("%Y-%m-%d")


def sin_hoy(v):
    if isinstance(v, dict):
        return {k: sin_hoy(x) for k, x in v.items()}
    if isinstance(v, (list, tuple)):
        return [sin_hoy(x) for x in v]
    return "<hoy>" if v == hoy() else v


class Graba(D.Client):
    """El Client de diff.py, pero apunta la petición exacta y la respuesta. Lo que cambia en cada corrida (las fichas que
    emite el servidor) se guarda con nombre y las peticiones siguientes lo usan como {{nombre}}."""

    def __init__(self, port, fijas):
        super().__init__(port)
        self.pasos, self.fichas, self.cuenta = [], {v: k for k, v in fijas.items()}, {}

    def con_nombre(self, valor):
        for ficha, nombre in self.fichas.items():
            valor = valor.replace(ficha, "{{" + nombre + "}}")
            if valor[:-3] == ficha[:-3]:
                valor = "{{" + nombre + ":firma alterada}}"
        return valor

    def guarda(self, ficha, de):
        d = json.loads(base64.urlsafe_b64decode(ficha.split(".")[1] + "=="))
        self.cuenta[d["typ"]] = self.cuenta.get(d["typ"], 0) + 1
        nombre = f"{d['typ']}{self.cuenta[d['typ']]}"
        self.fichas[ficha] = nombre
        dura = d.pop("exp") - d.pop("iat")
        if re.fullmatch(r"[0-9a-f]{32}", d.get("vid", "")):
            d["vid"] = "<32 hex>"
        if re.fullmatch(r"[0-9a-f-]{36}", d.get("jti", "")):
            d["jti"] = "<uuid>"
        return {"nombre": nombre, "de": de, "trae": d, "dura": dura}

    def req(self, label, method, path, headers=None, body=None, raw=None, cookie=True, record=True):
        paso = {"caso": label}
        if label in D.UN_SEGUNDO_CADA_UNA:
            paso["espera"] = "otro segundo"
            time.sleep(1.05 - time.time() % 1)
        if label in D.ESPERA:
            paso["espera"] = D.ESPERA[label]
            time.sleep(D.ESPERA[label])
        h, datos = dict(headers or {}), None
        if body is not None:
            datos = json.dumps(body).encode()
            h.setdefault("content-type", "application/json")
        if raw is not None:
            datos = raw
            # Lo que urllib ponía por su cuenta en diff.py; un cuerpo sin content-type de verdad va con "" y no se manda.
            if "content-type" not in h:
                h["content-type"] = "application/x-www-form-urlencoded"
        if h.get("content-type") == "":
            del h["content-type"]
        if cookie and self.cookie:
            h["Cookie"] = self.cookie
        h.setdefault("User-Agent", "contrato/1")
        cn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=60)
        cn.putrequest(method, path, skip_accept_encoding=True)
        for k, v in h.items():
            cn.putheader(k, v)
        if datos is not None or method in ("POST", "PUT"):
            cn.putheader("Content-Length", str(len(datos or b"")))
        cn.endheaders(datos)
        r = cn.getresponse()
        texto, self.last_headers = r.read().decode(), r.headers
        cn.close()
        paso["pide"] = {"metodo": method, "ruta": path, "cabeceras": {k: self.con_nombre(v) for k, v in h.items()}}
        if datos is not None:
            paso["pide"]["cuerpo"] = datos.decode()
        cab = {k: [D.norm_hdr(k, x, self.port) for x in r.headers.get_all(k)] for k in D.KEEP_HDRS if r.headers.get_all(k)}
        paso["contesta"] = {"estado": r.status, "cabeceras": cab}
        guarda = []
        for c in r.headers.get_all("set-cookie") or []:
            if m := D.JWT.search(c):
                guarda.append(self.guarda(m.group(), "set-cookie"))
        try:
            if path.endswith("/openapi.json"):
                raise ValueError("se compara byte a byte, como en diff.py")
            j = self.last_json = json.loads(texto)
        except ValueError:
            self.last_json, paso["contesta"]["texto"] = None, texto
        else:
            if isinstance(j, dict):
                guarda += [self.guarda(j[k], k) for k in ("token", "access_token") if k in j]
            if path.startswith("/api/platform/municipios") and r.status == 200:
                filtro = re.sub(r"[?&]limit=\d+", "", path)
                if filtro == path:
                    self.vars["municipios " + path] = j
                todos = self.vars["municipios " + filtro]
                j = {k: D.empates(x, todos[k]) for k, x in j.items()}
            paso["contesta"]["json"] = sin_hoy(D.norm_json(j))
        if guarda:
            paso["guarda"] = guarda
        self.pasos.append(paso)
        return r.status


def base(siembra):
    D.setup_db(BD)
    for s in siembra:
        D.mdb(BD, s)


def corre(entorno, siembra, fijas, casos):
    base(siembra)
    p = D.start("py", BD, D.PORT_PY, entorno)
    try:
        c = Graba(D.PORT_PY, fijas)
        casos(c)
    finally:
        D.stop(p)
    env = {k: v for k, v in {**D.BASE_ENV, **(entorno or {})}.items() if k != "TURNSTILE_VERIFY_URL"}
    return {"entorno": env, "siembra": siembra, "fichas": fijas, "pasos": c.pasos, "tablas": sin_hoy(D.dump(BD))}


def escribe(nombre, que_es, datos):
    archivo = SALIDA / f"{nombre}.json"
    archivo.write_text(json.dumps({"que_es": que_es, **datos}, ensure_ascii=False, indent=1) + "\n")
    print(f"{archivo.relative_to(D.ROOT)}: {len(datos.get('pasos') or datos['casos'])} casos, {archivo.stat().st_size // 1024} KB")


def main():
    if (falta := 86400 - time.time() % 86400) < 300:
        sys.exit(f"faltan {falta:.0f} s para que cambie el día en UTC: las cifras del día se partirían en dos; espera a que pase")
    SALIDA.mkdir(exist_ok=True)
    mock = D.start_mock()
    clave = D.hash_pw()  # lo calcula argon2-cffi
    admins = [f"INSERT INTO admin_user (username,password_hash,is_active) VALUES ('{D.ADMIN_USER}','{clave}',1),('inactivo','{clave}',0)"]
    version = subprocess.run([str(D.PY), "-c", "import sys,fastapi,pydantic; print(sys.version.split()[0], fastapi.__version__, pydantic.VERSION)"],
                             check=True, capture_output=True, text=True).stdout.split()
    de = f"Grabado del backend Python el {hoy()} (Python {version[0]}, FastAPI {version[1]}, Pydantic {version[2]}) con tests/contract/grabar.py. Datos inventados."

    def desarrollo(c):
        D.scenario(c, dict(fijas))
        # diff.py no podía probarlo: urllib siempre pone un content-type
        c.req("session sin content-type", "POST", "/api/public/session", {"content-type": "", "CF-Connecting-IP": "203.0.113.99"},
              raw=b'{"turnstile_token":"dev-bypass"}')

    fijas = fichas_fijas()
    try:
        escribe("desarrollo", de, corre(None, admins, fijas, desarrollo))
        escribe("produccion", de, corre(D.PROD_ENV, admins, {}, lambda c: D.prod_scenario(c, {})))
        J, P = D.SECRETS["JWT_SECRET"], D.SECRETS["PUBLIC_TOKEN_SECRET"]
        fp = dict(acceso_pyjwt=pyjwt(J, {"typ": "access", "sub": "1", "username": D.ADMIN_USER}),
                  refresh_pyjwt=pyjwt(J, {"typ": "refresh", "sub": "1", "jti": JTI}), publica_pyjwt=pyjwt(P, {"typ": "public", "vid": "0123456789abcdef" * 2}))
        sesion = ("INSERT INTO admin_session (admin_user_id,refresh_jti,token_hash,expires_at) VALUES "
                  f"(1,'{JTI}','{hashlib.sha256(fp['refresh_pyjwt'].encode()).hexdigest()}','2099-12-31 00:00:00')")

        def de_python(c):
            c.req("me con acceso de PyJWT", "GET", "/api/auth/me", {"Authorization": "Bearer " + fp["acceso_pyjwt"]})
            c.req("collect con ficha pública de PyJWT", "POST", "/api/public/collect", {"X-Refleja-Token": fp["publica_pyjwt"]}, body={"events": [{"type": "restart"}]})
            c.req("ping con ficha pública de PyJWT", "POST", "/api/public/ping", {"X-Refleja-Token": fp["publica_pyjwt"]})
            vieja = {"Cookie": "refleja_rt=" + fp["refresh_pyjwt"]}
            c.req("refresh rota la sesión de Python", "POST", "/api/auth/refresh", vieja)
            c.cookie = c.last_headers.get_all("set-cookie")[0].split(";")[0]
            c.req("reuso de la cookie de Python", "POST", "/api/auth/refresh", vieja, cookie=False)
            c.req("la sesión nueva cae con el reuso", "POST", "/api/auth/refresh")
        escribe("fichas_de_python", de, corre(None, admins + [sesion], fp, de_python))

        casos = []
        for que, env in D.ARRANQUES:
            codigo, salida = D.startup_fail("py", env, que)
            variable = [k for k in env if k != "ENV"][0]
            assert codigo != 0 and variable in salida, (que, codigo, salida[-300:])
            casos.append({"caso": que, "entorno": env, "no_arranca_y_menciona": variable})
        escribe("arranque", de, {"entorno": {k: v for k, v in D.BASE_ENV.items() if k != "TURNSTILE_VERIFY_URL"}, "casos": casos})
    finally:
        mock.shutdown()
        D.mdb("mysql", f"DROP DATABASE IF EXISTS {BD}")


if __name__ == "__main__":
    main()
