; A deffacts that a reset refuses still selects the module in its name.
(defmodule OTHER)
(deffacts OTHER::seed (item old))
(defmodule MAIN)
(defglobal ?*resetting* = FALSE)
(defglobal ?*x* = (if ?*resetting*
  then
    (build "(deffacts OTHER::seed (item new))")
    (build "(defrule later =>)")
    (rules)
  else 0))
(defglobal ?*resetting* = TRUE)
(defrule first =>)
