; A module that a rule or callable builds is not current after it returns, but
; one that a top-level expression builds is.
(defmodule A)
(defrule r (declare (auto-focus TRUE)) => (build "(defmodule FROM-RULE)") (printout t "built" crlf))
