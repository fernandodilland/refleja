# No borres esta carpeta en el servidor

Aquí vivía el backend en Python. Ya no hay código, pero en producción **la API de Rust sigue usando esta carpeta**:

- `back/.env` es su configuración (no está en git).
- La unidad `refleja-api-rs.service` arranca parada en esta carpeta (`WorkingDirectory=…/back`).

Si se borra `back/` o `back/.env` en el servidor, la API no vuelve a arrancar. Tampoco corras ahí `git clean -x`: borra lo que
git ignora, y eso incluye el `.env`.

Cómo mudar el `.env` a otro lugar algún día, y qué sí se puede quitar: [`docs/migration/README.md` §13](../docs/migration/README.md).
El código Python completo está en la etiqueta `python-backend-final`.
