; The initial fact is the first deffacts of MAIN, so MAIN is current while the reset asserts
; it, although `B::start` has already selected B. Its query looks for the relation of MAIN.
(deffacts MAIN::m (p 7))
(defmodule B)
(defrule B::start (declare (auto-focus TRUE)) => (printout t "start" crlf))
(deffacts B::m (p 8))
(defglobal MAIN ?*g* = (progn (assert (p 7)) 1))
(defrule MAIN::r
  (initial-fact)
  (test (any-factp ((?f (sym-cat p))) (= (nth$ 1 ?f:implied) 7)))
  =>
  (printout t "r in " (get-current-module) crlf))
