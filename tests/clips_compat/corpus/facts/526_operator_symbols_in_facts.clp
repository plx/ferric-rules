; `=`, `:`, `<-` and `::` are ordinary symbols, and `?`, `,` and a backquote
; continue one. Only a `<` ends a symbol and starts another.
(deftemplate item (slot name) (multislot tags))

(deffacts seed
  (plain =?x)
  (plain x : 1)
  (plain y <- 2)
  (plain M:: ::n a::b::c a:b)
  (plain a?b a,b ` ,c $x $)
  (item (name =1) (tags : =?x <- a<b <=> <<)))

(defrule add
  =>
  (assert (added x : <- =?y) (item (name :?z) (tags M:: :)))
  (assert-string "(parsed : <- =?x a:b)")
  (assert (<- first)))

(defrule show-plain
  (declare (salience -1))
  (plain $?all)
  =>
  (printout t "plain " (length$ ?all) " " ?all crlf))

(defrule show-item
  (declare (salience -2))
  (item (name ?name) (tags $?tags))
  =>
  (printout t "item " ?name " " (length$ ?tags) " " ?tags crlf))

(defrule show-others
  (declare (salience -3))
  (or (added $?all) (parsed $?all) (<- $?all))
  =>
  (printout t (length$ ?all) " " ?all crlf))
