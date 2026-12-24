; MAIN's imports are not checked against its own definitions, but those can no
; longer be replaced. The refused ones leave the first in place.
(deffunction MAIN::f () main)
(defmodule A (export deffunction ?ALL))
(deffunction A::f () a)
(defmodule MAIN (import A ?ALL) (export ?ALL))
(defrule MAIN::r =>
  (printout t (MAIN::f) " " (A::f) crlf)
  (printout t (build "(deffunction MAIN::f () again)") crlf)
  (printout t (build "(deffunction A::f () again)") crlf)
  (printout t (build "(deffunction MAIN::g () (MAIN::f))") crlf)
  (printout t (MAIN::f) " " (A::f) " " (funcall g) crlf))
