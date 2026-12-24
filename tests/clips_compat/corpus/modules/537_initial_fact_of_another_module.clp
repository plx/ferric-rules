; Only modules that see the deftemplate of MAIN cannot give initial-fact fields.
(defmodule B)
(deffacts B::start (initial-fact 1 2))
(defrule B::use (initial-fact ?x $?rest) => (printout t ?x " " ?rest crlf))
(defrule MAIN::first => (focus B))
