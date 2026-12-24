; An error while a rule is built over a fact does not end the actions that build
; it, but a later assertion that repeats the error does.
(deffacts d (item b) (item 4) (go))
(deffunction say (?x) (printout t "say " ?x crlf) TRUE)
(defrule build (go) =>
  (printout t "build" crlf)
  (build "(defrule built (item ?x&:(> ?x 0)&:(say ?x)) => (printout t \"built \" ?x crlf))")
  (printout t "go on" crlf)
  (assert (item c))
  (printout t "never" crlf))
