; Without a value, bind evaluates the initializer again, with its output.
(defmodule LIB (export ?ALL))
(deffunction LIB::hidden (?x) (printout t "init ") (+ ?x 6))
(defglobal LIB ?*step* = 1 ?*level* = (hidden ?*step*))
(defmodule APP (import LIB defglobal level step))
(defrule APP::r (declare (auto-focus TRUE)) =>
  (bind ?*level* 9)
  (printout t "[" (bind ?*level*) "] " ?*level* crlf)
  (focus LIB))
(defrule LIB::s =>
  (bind ?*step* 10)
  (printout t (bind ?*level*) crlf))
