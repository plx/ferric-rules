(defmodule A)
(defglobal ?*a* = (reset) ?*b* = ?*a*)
(defrule r => (printout t (get-defglobal-list MAIN) (get-defglobal-list A) "b=(" ?*b* ")" crlf))
