; Only a file can start with a byte order mark. In a string it belongs to a symbol,
; so that the text for `build` holds no construct.
(defrule run
  =>
  (printout t (eq (eval "﻿abc") abc) " " (str-length (eval "﻿abc")) crlf)
  (printout t (eq (string-to-field "﻿abc") (eval "﻿abc")) crlf)
  (printout t (build "﻿(deffacts more (b))") " " (build "(deffacts more (b))") crlf))
