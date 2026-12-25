//! Contrato HTTP de la API: repite contra el binario real las peticiones guardadas en `tests/contrato/*.json` y compara
//! estado, cabeceras, cuerpo y tablas con lo que contestaba el backend Python que esta API reemplazó.
//!
//! Las referencias se grabaron del Python de verdad el 25-dic-2026 (cada archivo lo dice en `que_es`). Son el contrato: si
//! un cambio a propósito las hace fallar, se edita a mano el caso que cambió y se explica en el commit.
//!
//! Necesita MariaDB: `scripts/mariadb_local.sh start` y `cargo test --release --test contrato -- --ignored`. Lo corre
//! `scripts/compilar.sh`. Van con `ignore` para que un `cargo test` sin base no falle; nunca se saltan en silencio.
//! Todos los datos son inventados y no se lee ningún `.env`.
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde_json::{json, Map, Value};
use sha2::Sha256;
use sqlx::{Connection, Executor, MySqlConnection, Row};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CABECERAS: [&str; 11] = [
    "content-type",
    "allow",
    "www-authenticate",
    "location",
    "vary",
    "access-control-allow-origin",
    "access-control-allow-methods",
    "access-control-allow-headers",
    "access-control-allow-credentials",
    "access-control-max-age",
    "set-cookie",
];

// ---------------------------------------------------------------- archivos y base
fn raiz() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn lee(nombre: &str) -> Value {
    let archivo = raiz().join("tests/contrato").join(format!("{nombre}.json"));
    let texto = std::fs::read_to_string(&archivo).expect("archivo de referencias");
    serde_json::from_str(&texto).expect("referencias en JSON")
}

/// Servidor de MariaDB local, sin nombre de base (`CONTRATO_BD` para usar otro que no sea el de mariadb_local.sh).
fn servidor_bd() -> String {
    std::env::var("CONTRATO_BD")
        .unwrap_or_else(|_| "mysql://refleja:dev_only_pw@127.0.0.1:33306".into())
}

fn texto(v: &Value) -> &str {
    v.as_str().expect("texto")
}

fn lista(v: &Value) -> &Vec<Value> {
    v.as_array().expect("lista")
}

struct Base {
    nombre: String,
    con: MySqlConnection,
}

impl Base {
    /// Crea la base desde cero con el esquema de `migrations/` y siembra los renglones del archivo.
    async fn nueva(nombre: &str, siembra: &Value) -> Base {
        let mut con = MySqlConnection::connect(&servidor_bd())
            .await
            .expect("MariaDB local: corre antes scripts/mariadb_local.sh start");
        let esquema = std::fs::read_to_string(raiz().join("migrations/0001_baseline.sql"))
            .expect("migrations/0001_baseline.sql");
        for sql in [
            format!("DROP DATABASE IF EXISTS {nombre}"),
            format!("CREATE DATABASE {nombre} CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"),
            format!("USE {nombre}"),
            esquema,
        ] {
            con.execute(sqlx::raw_sql(&sql)).await.expect("esquema");
        }
        for sql in lista(siembra) {
            con.execute(sqlx::raw_sql(texto(sql)))
                .await
                .expect("siembra");
        }
        Base {
            nombre: nombre.into(),
            con,
        }
    }

    /// Renglones como texto, igual que los imprime el cliente `mariadb`.
    async fn filas(&mut self, sql: &str) -> Value {
        let filas = self
            .con
            .fetch_all(sqlx::raw_sql(sql))
            .await
            .expect("consulta");
        filas
            .iter()
            .map(|f| {
                (0..f.len())
                    .map(|i| Value::from(f.get_unchecked::<String, _>(i)))
                    .collect::<Value>()
            })
            .collect()
    }

    /// Lo que la API dejó escrito en las 8 tablas, sin ids, sales ni horas.
    async fn tablas(&mut self) -> Value {
        let consultas = [
            ("visitor", "SELECT IFNULL(country,'NULL'),IFNULL(device,'NULL'),page_views,events_count,run_count,completed_count,action_count FROM visitor"),
            ("form_run", "SELECT run_uid,IFNULL(age_bucket,'NULL'),IFNULL(flow_type,'NULL'),started,max_step,IFNULL(last_question_id,'NULL'),completed,IFNULL(municipio,'NULL'),IFNULL(risk_level,'NULL'),score_psicologica,score_fisica,score_economica,score_patrimonial,score_sexual,score_intimidacion,IFNULL(counted,'NULL') FROM form_run ORDER BY run_uid"),
            ("question_stat", "SELECT question_id,reached_count,answered_count FROM question_stat ORDER BY question_id"),
            ("event_counter", "SELECT name,`count` FROM event_counter ORDER BY name"),
            ("daily_metric", "SELECT metric_date,page_views,form_starts,form_completes,minors,new_visitors FROM daily_metric ORDER BY metric_date"),
            ("admin_login", "SELECT username,IFNULL(browser,'NULL'),IFNULL(os,'NULL'),IFNULL(device,'NULL'),IFNULL(country,'NULL'),IFNULL(user_agent,'NULL') FROM admin_login ORDER BY id"),
            ("admin_session", "SELECT (revoked_at IS NOT NULL),CHAR_LENGTH(token_hash),IFNULL(CHAR_LENGTH(user_agent_hash),'NULL') FROM admin_session ORDER BY id"),
            ("admin_user", "SELECT username,is_active,(last_login_at IS NOT NULL),LEFT(password_hash,30) FROM admin_user ORDER BY username"),
        ];
        let mut todas = Map::new();
        for (tabla, sql) in consultas {
            todas.insert(tabla.into(), sin_hoy(self.filas(sql).await));
        }
        tablas_comparables(Value::Object(todas))
    }

    async fn borra(mut self) {
        let sql = format!("DROP DATABASE IF EXISTS {}", self.nombre);
        self.con
            .execute(sqlx::raw_sql(&sql))
            .await
            .expect("borrar la base de la prueba");
    }
}

/// `visitor` se ordena por contenido (no tiene otro orden) y `counted` se compara como JSON, no como texto.
fn tablas_comparables(mut t: Value) -> Value {
    t["visitor"]
        .as_array_mut()
        .expect("visitor")
        .sort_by_key(|f| f.to_string());
    for fila in t["form_run"].as_array_mut().expect("form_run") {
        let contadas = fila
            .as_array_mut()
            .expect("fila")
            .last_mut()
            .expect("counted");
        if let Ok(v) = serde_json::from_str(texto(contadas)) {
            *contadas = v;
        }
    }
    t
}

// ---------------------------------------------------------------- Turnstile simulado y la API
/// Contesta `success` solo a la ficha «good-token». Vive lo que viva el proceso de pruebas.
fn turnstile_simulado() -> String {
    let oye = TcpListener::bind("127.0.0.1:0").expect("puerto libre");
    let url = format!("http://{}/siteverify", oye.local_addr().expect("puerto"));
    std::thread::spawn(move || {
        for con in oye.incoming() {
            let mut con = con.expect("conexión");
            std::thread::spawn(move || {
                let mut pedido = Vec::new();
                let mut trozo = [0u8; 4096];
                loop {
                    let n = con.read(&mut trozo).unwrap_or(0);
                    pedido.extend_from_slice(&trozo[..n]);
                    let visto = String::from_utf8_lossy(&pedido).to_lowercase();
                    let largo = visto
                        .split("content-length:")
                        .nth(1)
                        .and_then(|r| r.lines().next()?.trim().parse::<usize>().ok());
                    let cuerpo = visto.split_once("\r\n\r\n").map(|x| x.1.len());
                    if n == 0 || matches!((largo, cuerpo), (Some(l), Some(c)) if c >= l) {
                        break;
                    }
                }
                let bien = String::from_utf8_lossy(&pedido).contains("response=good-token");
                let cuerpo = json!({ "success": bien }).to_string();
                let _ = write!(
                    con,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{cuerpo}",
                    cuerpo.len()
                );
            });
        }
    });
    url
}

fn orden_api(bd: &str, puerto: u16, entornos: [&Value; 2]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_refleja-api"));
    // Entorno vacío y una carpeta sin `.env`: lo que tenga puesto esta máquina no cambia el resultado.
    c.env_clear().current_dir(env!("CARGO_TARGET_TMPDIR"));
    for (k, v) in entornos
        .iter()
        .flat_map(|e| e.as_object().expect("entorno"))
    {
        c.env(k, texto(v));
    }
    c.env("DATABASE_URL", format!("{}/{bd}", servidor_bd()))
        .env("APP_PORT", puerto.to_string())
        .env("RUST_LOG", "warn")
        .env(
            "FORMULARIO_PATH",
            raiz().join("tests/contrato/formulario.json"),
        );
    c
}

struct Api {
    proceso: Child,
    puerto: u16,
}

impl Drop for Api {
    fn drop(&mut self) {
        let _ = self.proceso.kill();
        let _ = self.proceso.wait();
    }
}

impl Api {
    fn arranca(bd: &str, entorno: &Value) -> Api {
        let puerto = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("puerto libre")
            .port();
        let turnstile = json!({ "TURNSTILE_VERIFY_URL": turnstile_simulado() });
        let bitacora = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{bd}.log"));
        let mut proceso = orden_api(bd, puerto, [entorno, &turnstile])
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&bitacora).expect("bitácora"))
            .spawn()
            .expect("arrancar refleja-api");
        let limite = Instant::now() + Duration::from_secs(30);
        while TcpStream::connect(("127.0.0.1", puerto)).is_err() {
            if let Some(s) = proceso.try_wait().expect("estado del proceso") {
                panic!(
                    "refleja-api terminó al arrancar ({s}): {}",
                    bitacora.display()
                );
            }
            assert!(Instant::now() < limite, "refleja-api no abrió su puerto");
            std::thread::sleep(Duration::from_millis(50));
        }
        Api { proceso, puerto }
    }
}

// ---------------------------------------------------------------- HTTP a mano: lo que se manda es exactamente lo guardado
struct Respuesta {
    estado: u16,
    cabeceras: Vec<(String, String)>,
    cuerpo: String,
}

impl Respuesta {
    fn todas<'a>(&'a self, nombre: &'a str) -> impl Iterator<Item = &'a str> {
        self.cabeceras
            .iter()
            .filter(move |(k, _)| k == nombre)
            .map(|(_, v)| v.as_str())
    }
}

fn pide(
    puerto: u16,
    metodo: &str,
    ruta: &str,
    cab: &[(String, String)],
    cuerpo: Option<&str>,
) -> Respuesta {
    let mut con = TcpStream::connect(("127.0.0.1", puerto)).expect("conectar con la API");
    con.set_read_timeout(Some(Duration::from_secs(60)))
        .expect("tiempo límite");
    let mut p =
        format!("{metodo} {ruta} HTTP/1.1\r\nHost: 127.0.0.1:{puerto}\r\nConnection: close\r\n");
    for (k, v) in cab {
        p += &format!("{k}: {v}\r\n");
    }
    if cuerpo.is_some() || matches!(metodo, "POST" | "PUT") {
        p += &format!("Content-Length: {}\r\n", cuerpo.unwrap_or("").len());
    }
    p += "\r\n";
    p += cuerpo.unwrap_or("");
    con.write_all(p.as_bytes()).expect("mandar la petición");
    let mut todo = Vec::new();
    con.read_to_end(&mut todo).expect("leer la respuesta");
    let todo = String::from_utf8(todo).expect("respuesta en UTF-8");
    let (cabeza, cuerpo) = todo.split_once("\r\n\r\n").expect("respuesta HTTP");
    let mut renglones = cabeza.split("\r\n");
    let estado = renglones
        .next()
        .and_then(|l| l.split(' ').nth(1)?.parse().ok())
        .expect("estado HTTP");
    let cabeceras: Vec<(String, String)> = renglones
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.to_lowercase(), v.trim().to_string()))
        .collect();
    assert!(
        !cabeceras.iter().any(|(k, _)| k == "transfer-encoding"),
        "respuesta por trozos: este cliente no la entiende"
    );
    Respuesta {
        estado,
        cabeceras,
        cuerpo: cuerpo.into(),
    }
}

// ---------------------------------------------------------------- lo que cambia en cada corrida
/// Primer JWT que aparezca en el texto (`eyJ….….…`).
fn busca_jwt(s: &str) -> Option<&str> {
    let de = &s[s.find("eyJ")?..];
    let fin = de
        .find(|c: char| !(c.is_ascii_alphanumeric() || "-_.".contains(c)))
        .unwrap_or(de.len());
    let ficha = &de[..fin];
    let partes: Vec<&str> = ficha.split('.').collect();
    (partes.len() == 3 && partes.iter().all(|p| !p.is_empty())).then_some(ficha)
}

/// `2026-12-25T10:20:30` con o sin fracción de segundo.
fn es_hora(s: &str) -> bool {
    let (hora, fraccion) = s.split_once('.').unwrap_or((s, "0"));
    hora.len() == 19
        && hora
            .bytes()
            .zip("0000-00-00T00:00:00".bytes())
            .all(|(c, m)| {
                if m == b'0' {
                    c.is_ascii_digit()
                } else {
                    c == m
                }
            })
        && !fraccion.is_empty()
        && fraccion.bytes().all(|c| c.is_ascii_digit())
}

fn hoy() -> String {
    chrono::Utc::now().format("%Y-%m-%d").to_string()
}

fn sin_hoy(v: Value) -> Value {
    match v {
        Value::Object(m) => m.into_iter().map(|(k, x)| (k, sin_hoy(x))).collect(),
        Value::Array(a) => a.into_iter().map(sin_hoy).collect(),
        Value::String(s) if s == hoy() => "<hoy>".into(),
        otro => otro,
    }
}

fn normaliza(v: Value, clave: &str) -> Value {
    match v {
        Value::Object(mut m) => {
            // Textos libres del analizador de JSON y de fechas: se comparan tipo, lugar y estado, no la redacción (ADR-008).
            let libre = matches!(
                m.get("type").and_then(Value::as_str),
                Some("json_invalid" | "date_from_datetime_parsing")
            );
            if libre && m.contains_key("loc") {
                m.insert("msg".into(), "<msg>".into());
                m.insert("ctx".into(), "<ctx>".into());
            }
            m.into_iter()
                .map(|(k, x)| {
                    let x = normaliza(x, &k);
                    (k, x)
                })
                .collect()
        }
        Value::Array(a) => a.into_iter().map(|x| normaliza(x, "")).collect(),
        Value::String(s) if busca_jwt(&s) == Some(s.as_str()) => "<jwt>".into(),
        Value::String(s) if es_hora(&s) => "<ts>".into(),
        Value::Number(n) if clave == "seconds_ago" && n.is_i64() => "<n>".into(),
        otro => otro,
    }
}

fn normaliza_cabecera(nombre: &str, valor: &str, puerto: u16) -> String {
    let mut v = valor.replace(&format!("127.0.0.1:{puerto}"), "HOST");
    if nombre == "allow" {
        let mut metodos: Vec<&str> = v.split(',').map(str::trim).collect();
        metodos.sort_unstable();
        v = metodos.join(", ");
    }
    if nombre == "set-cookie" {
        if let Some(f) = busca_jwt(&v) {
            v = v.replace(f, "<jwt>");
        }
        if let Some(i) = v.find("expires=") {
            let fin = v[i..].find(';').map_or(v.len(), |n| i + n);
            v.replace_range(i..fin, "expires=<date>");
        }
    }
    v
}

/// `/municipios` ordena solo por cantidad y, entre iguales, MariaDB contesta un orden distinto en cada conexión: entre
/// iguales se ordena por nombre. Si el LIMIT deja fuera a algún igual (`todos` es la lista sin cortar), cuál sale es azar:
/// van los candidatos, y aquí se comprueba que sea uno de ellos. Sin empate, nombre y lugar se comparan tal cual.
fn empates(items: &Value, todos: &Value) -> Value {
    let cuantos = |x: &Value| x["count"].clone();
    let items = lista(items);
    let mut sale = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let n = cuantos(&items[i]);
        let mut grupo: Vec<Value> = items[i..]
            .iter()
            .take_while(|x| cuantos(x) == n)
            .cloned()
            .collect();
        if items[i + grupo.len()..].iter().any(|x| cuantos(x) == n) {
            return Value::Array(items.clone()); // no viene de mayor a menor: que se vea como diferencia
        }
        let mut iguales: Vec<&str> = lista(todos)
            .iter()
            .filter(|x| cuantos(x) == n)
            .map(|x| texto(&x["municipio"]))
            .collect();
        iguales.sort_unstable();
        i += grupo.len();
        if iguales.len() > grupo.len()
            && grupo
                .iter()
                .all(|x| iguales.contains(&texto(&x["municipio"])))
        {
            grupo.fill(json!({"uno de": iguales, "count": n}));
        } else {
            grupo.sort_by_key(|x| x["municipio"].to_string());
        }
        sale.append(&mut grupo);
    }
    Value::Array(sale)
}

fn sin_limite(ruta: &str) -> String {
    match ruta.find("limit=") {
        Some(i) => {
            let fin = ruta[i..].find('&').map_or(ruta.len(), |n| i + n);
            format!("{}{}", &ruta[..i - 1], &ruta[fin..])
        }
        None => ruta.into(),
    }
}

/// Una ficha que emitió la API: firma HS256 hecha aquí (no con el código que se prueba), datos y duración.
fn revisa_ficha(ficha: &str, entorno: &Value) -> Result<(Value, i64), String> {
    let partes: Vec<&str> = ficha.split('.').collect();
    let abre = |p: &str| -> Result<Value, String> {
        let b = URL_SAFE_NO_PAD.decode(p).map_err(|e| e.to_string())?;
        serde_json::from_slice(&b).map_err(|e| e.to_string())
    };
    if abre(partes[0])? != json!({"alg": "HS256", "typ": "JWT"}) {
        return Err(format!("encabezado {}", partes[0]));
    }
    let mut datos = abre(partes[1])?;
    let secreto = if datos["typ"] == "public" {
        &entorno["PUBLIC_TOKEN_SECRET"]
    } else {
        &entorno["JWT_SECRET"]
    };
    let mut m = Hmac::<Sha256>::new_from_slice(texto(secreto).as_bytes()).expect("hmac");
    m.update(format!("{}.{}", partes[0], partes[1]).as_bytes());
    let firma = URL_SAFE_NO_PAD
        .decode(partes[2])
        .map_err(|e| e.to_string())?;
    m.verify_slice(&firma)
        .map_err(|_| "la firma no es HMAC-SHA256 con el secreto de la prueba")?;
    let d = datos.as_object_mut().expect("datos de la ficha");
    let numero = |v: Option<Value>| v.and_then(|x| x.as_i64()).ok_or("falta iat o exp");
    let dura = numero(d.shift_remove("exp"))? - numero(d.shift_remove("iat"))?;
    let hex = |s: &str| {
        s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    };
    for (campo, largo, marca) in [("vid", 32, "<32 hex>"), ("jti", 36, "<uuid>")] {
        if let Some(Value::String(s)) = d.get(campo) {
            if s.len() == largo && hex(&s.replace('-', "")) {
                d.insert(campo.into(), marca.into());
            }
        }
    }
    Ok((datos, dura))
}

// ---------------------------------------------------------------- repetir los casos
struct Repite<'a> {
    puerto: u16,
    entorno: &'a Value,
    fichas: HashMap<String, String>,
    municipios: HashMap<String, Value>,
}

impl Repite<'_> {
    /// Cambia `{{nombre}}` por la ficha que emitió la API en esta corrida (o la fija del archivo).
    fn con_fichas(&self, valor: &str) -> String {
        let Some((antes, resto)) = valor.split_once("{{") else {
            return valor.into();
        };
        let (nombre, despues) = resto.split_once("}}").expect("}} de cierre");
        let (nombre, alterada) = match nombre.split_once(':') {
            Some((n, "firma alterada")) => (n, true),
            _ => (nombre, false),
        };
        let mut ficha = self.fichas[nombre].clone();
        if alterada {
            let fin = ficha.split_off(ficha.len() - 3);
            ficha += if fin == "aaa" { "bbb" } else { "aaa" };
        }
        format!("{antes}{ficha}{despues}")
    }

    /// Corre un caso y devuelve en qué se distingue de la referencia (vacío = igual).
    fn caso(&mut self, paso: &Value) -> Vec<String> {
        match &paso["espera"] {
            // Filas que luego se listan por fecha: las fechas guardan segundos, cada una va en el suyo.
            Value::String(_) => {
                let ahora = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("reloj")
                    .subsec_millis();
                std::thread::sleep(Duration::from_millis(1050 - u64::from(ahora)));
            }
            Value::Number(n) => {
                std::thread::sleep(Duration::from_secs(n.as_u64().expect("segundos")))
            }
            _ => {}
        }
        let (p, espero) = (&paso["pide"], &paso["contesta"]);
        let ruta = texto(&p["ruta"]);
        let cab: Vec<(String, String)> = p["cabeceras"]
            .as_object()
            .expect("cabeceras")
            .iter()
            .map(|(k, v)| (k.clone(), self.con_fichas(texto(v))))
            .collect();
        let r = pide(
            self.puerto,
            texto(&p["metodo"]),
            ruta,
            &cab,
            p["cuerpo"].as_str(),
        );
        let mut mal = Vec::new();
        let mut compara = |que: &str, espero: &Value, llego: &Value| {
            if espero != llego {
                mal.push(format!(
                    "    {que}:\n      se espera: {}\n      contestó:  {}",
                    recorta(espero),
                    recorta(llego)
                ));
            }
        };
        compara("estado", &espero["estado"], &json!(r.estado));
        let mut cabeceras = Map::new();
        for k in CABECERAS {
            let v: Vec<Value> = r
                .todas(k)
                .map(|x| normaliza_cabecera(k, x, self.puerto).into())
                .collect();
            if !v.is_empty() {
                cabeceras.insert(k.into(), v.into());
            }
        }
        compara("cabeceras", &espero["cabeceras"], &Value::Object(cabeceras));
        let mut crudo = Value::Null;
        if let Some(t) = espero.get("texto") {
            compara("texto", t, &json!(r.cuerpo));
        } else {
            crudo = serde_json::from_str(&r.cuerpo).unwrap_or(Value::Null);
            let mut j = crudo.clone();
            if ruta.starts_with("/api/platform/municipios") && r.estado == 200 {
                let entera = sin_limite(ruta);
                if entera == ruta {
                    self.municipios.insert(entera.clone(), crudo.clone());
                }
                let todos = &self.municipios[&entera];
                for k in ["items", "directory"] {
                    j[k] = empates(&crudo[k], &todos[k]);
                }
            }
            compara("cuerpo", &espero["json"], &sin_hoy(normaliza(j, "")));
        }
        for g in paso["guarda"].as_array().into_iter().flatten() {
            let ficha = match texto(&g["de"]) {
                "set-cookie" => r.todas("set-cookie").find_map(busca_jwt),
                campo => crudo[campo].as_str(),
            };
            let llego = match ficha.map(|f| revisa_ficha(f, self.entorno)) {
                Some(Ok((trae, dura))) => json!({"trae": trae, "dura": dura}),
                Some(Err(e)) => e.into(),
                None => "no emitió la ficha".into(),
            };
            compara(
                &format!("ficha de {}", texto(&g["de"])),
                &json!({"trae": g["trae"], "dura": g["dura"]}),
                &llego,
            );
            self.fichas.insert(
                texto(&g["nombre"]).into(),
                ficha.unwrap_or("sin-ficha").into(),
            );
        }
        mal
    }
}

fn recorta(v: &Value) -> String {
    let s = v.to_string();
    match s.char_indices().nth(700) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s,
    }
}

/// Las cifras del día van por fecha UTC: si cambia a media prueba se parten en dos renglones.
fn lejos_de_medianoche() {
    let falta = 86_400 - chrono::Utc::now().timestamp().rem_euclid(86_400);
    if falta < 180 {
        std::thread::sleep(Duration::from_secs(falta as u64 + 1));
    }
}

async fn repite(archivo: &str) {
    lejos_de_medianoche();
    let d = lee(archivo);
    let mut base = Base::nueva(&format!("refleja_contrato_{archivo}"), &d["siembra"]).await;
    let api = Api::arranca(&base.nombre, &d["entorno"]);
    let mut r = Repite {
        puerto: api.puerto,
        entorno: &d["entorno"],
        fichas: d["fichas"]
            .as_object()
            .expect("fichas")
            .iter()
            .map(|(k, v)| (k.clone(), texto(v).into()))
            .collect(),
        municipios: HashMap::new(),
    };
    let pasos = lista(&d["pasos"]);
    let mut fallas = Vec::new();
    for paso in pasos {
        let mal = r.caso(paso);
        if !mal.is_empty() {
            fallas.push(format!("  ✗ {}\n{}", texto(&paso["caso"]), mal.join("\n")));
        }
    }
    let (espero, llego) = (tablas_comparables(d["tablas"].clone()), base.tablas().await);
    for (tabla, filas) in espero.as_object().expect("tablas") {
        if &llego[tabla] != filas {
            fallas.push(format!(
                "  ✗ tabla {tabla}\n      se espera: {}\n      quedó:     {}",
                recorta(filas),
                recorta(&llego[tabla])
            ));
        }
    }
    drop(api);
    base.borra().await;
    println!("{archivo}: {} casos y {} tablas", pasos.len(), 8);
    assert!(
        fallas.is_empty(),
        "{archivo}: {} de {} casos y tablas no coinciden\n{}",
        fallas.len(),
        pasos.len() + 8,
        fallas.join("\n")
    );
}

#[tokio::test]
#[ignore = "necesita scripts/mariadb_local.sh start; la corre scripts/compilar.sh"]
async fn desarrollo() {
    repite("desarrollo").await;
}

#[tokio::test]
#[ignore = "necesita scripts/mariadb_local.sh start; la corre scripts/compilar.sh"]
async fn produccion() {
    repite("produccion").await;
}

/// Sesiones y fichas que emitió el Python (PyJWT) siguen valiendo, y su reuso se detecta.
#[tokio::test]
#[ignore = "necesita scripts/mariadb_local.sh start; la corre scripts/compilar.sh"]
async fn fichas_de_python() {
    repite("fichas_de_python").await;
}

/// En producción no arranca con secretos por defecto o cortos, y dice cuál es.
#[tokio::test]
#[ignore = "necesita scripts/mariadb_local.sh start; la corre scripts/compilar.sh"]
async fn arranque() {
    let d = lee("arranque");
    // Con una base que sí sirve: que lo que lo detenga sea el secreto y no la conexión.
    let base = Base::nueva("refleja_contrato_arranque", &json!([])).await;
    for c in lista(&d["casos"]) {
        let mut p = orden_api(&base.nombre, 0, [&d["entorno"], &c["entorno"]])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("correr refleja-api");
        // Si sí arranca (justo lo que no debe pasar) se quedaría escuchando para siempre: se le corta y cuenta como falla.
        let limite = Instant::now() + Duration::from_secs(20);
        while p.try_wait().expect("estado del proceso").is_none() && Instant::now() < limite {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = p.kill();
        let salida = p.wait_with_output().expect("salida de refleja-api");
        let dijo =
            String::from_utf8_lossy(&salida.stderr) + String::from_utf8_lossy(&salida.stdout);
        let variable = texto(&c["no_arranca_y_menciona"]);
        assert!(
            !salida.status.success() && dijo.contains(variable),
            "{}: debía negarse a arrancar y mencionar {variable}; {}: {dijo}",
            texto(&c["caso"]),
            salida.status
        );
    }
    base.borra().await;
}

/// El hash que emite `refleja-admin` es el formato que leía argon2-cffi (la vuelta, uno de Python que Rust acepta, son los
/// `admin_user` sembrados en `desarrollo`).
#[test]
fn hash_de_refleja_admin() {
    let mut p = Command::new(env!("CARGO_BIN_EXE_refleja-admin"))
        .arg("hash-password")
        .env_clear()
        .current_dir(Path::new(env!("CARGO_TARGET_TMPDIR")))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("refleja-admin");
    p.stdin
        .take()
        .expect("entrada")
        .write_all("otra-clave-ñ-2026".as_bytes())
        .expect("mandar la clave");
    let salida = p.wait_with_output().expect("refleja-admin").stdout;
    let hash = String::from_utf8(salida).expect("texto");
    let partes: Vec<&str> = hash.trim().split('$').collect();
    assert_eq!(partes[..4], ["", "argon2id", "v=19", "m=65536,t=3,p=4"]);
    // sal de 16 bytes y hash de 32, en base64 sin relleno
    assert_eq!((partes[4].len(), partes[5].len()), (22, 43));
}
