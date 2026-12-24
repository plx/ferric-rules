; The rule goes on if the relation names a deftemplate that its module cannot see,
; whatever follows the relation, and if the refused fact is in an `assert` within the
; text.
(defmodule A)
(deftemplate A::item (slot v))
(defrule MAIN::run
  =>
  (printout t (assert-string "(A::item (v 1))") crlf)
  (printout t (assert-string "(A::item (v ?))") crlf)
  (printout t (assert-string "(b (assert (A::item (v 2))))") crlf)
  (printout t (assert-string "(b (assert (not 2)))") crlf)
  (printout t (assert-string "(b 1)") crlf))
