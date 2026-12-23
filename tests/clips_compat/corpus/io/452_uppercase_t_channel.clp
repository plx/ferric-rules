; T names the default router, as t does, in any spelling of the logical name.
(defglobal ?*out* = T)
(deffunction say (?r) (printout ?r "callable" crlf) (format ?r "fmt %d%n" 1))
(defrule r (channel ?c) => (printout T "a" crlf) (printout "T" "b" crlf) (printout ?c "c" crlf)
  (printout ?*out* "d" crlf) (bind ?l T) (printout ?l "e" crlf) (printout (sym-cat T) "f" crlf)
  (printout t (say T)) (format T "g%n"))
(deffacts d (channel T))
