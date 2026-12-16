# Fixtures

`dxl/` holds the design of a small contact application in Designer-format DXL, written for these
tests:

| File | Element |
|---|---|
| `scriptlibrary-contactutils.dxl` | LotusScript library `ContactUtils` with `IsValidEmail` |
| `form-contact.dxl` | Form `Contact` (alias `contact`): editable, computed and validated fields, a formula window title, and a LotusScript `Querysave` that uses the library |
| `view-contacts.dxl` | View `Contacts` (alias `contacts`) with a selection formula and a formula column |
| `agent-count-contacts.dxl` | LotusScript agent `Count Contacts` that prints the number of contacts |
| `agent-mark-reviewed.dxl` | Formula agent `Mark Reviewed` for selected documents |

The live test (`crates/domino-cli/tests/live.rs`) imports them into a new scratch database, in
the order above, because the form uses the library. They import, compile and run on Notes
14.5.1.
