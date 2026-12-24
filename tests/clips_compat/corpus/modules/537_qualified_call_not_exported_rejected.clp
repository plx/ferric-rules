(defmodule B)
(deffunction B::hidden () 1)
(defrule MAIN::r => (printout t (B::hidden) crlf))
